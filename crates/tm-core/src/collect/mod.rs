//! Echte Datenerfassung aus /proc und /sys.
//!
//! Alle Collectoren lesen aus einem [SysRoot], damit Tests gegen synthetische
//! Verzeichnisbäume laufen können. Fehlende Dateien führen nie zu einem Panic,
//! sondern zu leeren Listen oder None.

pub mod cpu;
pub mod disk;
pub mod drm;
pub mod fans;
pub mod gpu;
pub mod idle;
pub mod mem;
pub mod net;
pub mod nvml;
pub mod pci_ids;
pub mod privread;
pub mod procs;
pub mod xe_mem;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::model::Snapshot;

/// Wurzelpfade für /proc und /sys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SysRoot {
    pub proc: PathBuf,
    pub sys: PathBuf,
}

impl SysRoot {
    /// Das laufende System (/proc, /sys).
    pub fn system() -> Self {
        Self::from_root("/")
    }

    /// Ein Wurzelverzeichnis, das proc/ und sys/ enthält, z. B. / oder
    /// tests/fixtures/sysroot/basic.
    pub fn from_root(root: impl AsRef<Path>) -> Self {
        let root = root.as_ref();
        Self {
            proc: root.join("proc"),
            sys: root.join("sys"),
        }
    }

    /// true, wenn dies das laufende System ist. Nur dann werden Datenquellen
    /// außerhalb von proc/sys genutzt (Netzwerkadressen, nvidia-smi).
    pub fn is_system(&self) -> bool {
        self.proc == Path::new("/proc") && self.sys == Path::new("/sys")
    }
}

impl Default for SysRoot {
    fn default() -> Self {
        Self::system()
    }
}

/// Sammelt Snapshots und merkt sich die vorherigen Zählerstände für Deltas.
///
/// Prozesse werden aus /proc gelesen.
pub struct Collector {
    root: SysRoot,
    cpu: cpu::CpuCollector,
    disk: disk::DiskCollector,
    net: net::NetCollector,
    gpu: gpu::GpuCollector,
    procs: procs::ProcCollector,
}

impl Collector {
    /// Collector für das laufende System.
    pub fn new() -> Self {
        Self::with_root(SysRoot::system())
    }

    /// Collector für ein beliebiges Wurzelverzeichnis.
    pub fn with_root(root: SysRoot) -> Self {
        Self {
            cpu: cpu::CpuCollector::new(root.clone()),
            disk: disk::DiskCollector::new(root.clone()),
            net: net::NetCollector::new(root.clone()),
            gpu: gpu::GpuCollector::new(root.clone()),
            procs: procs::ProcCollector::new(root.clone()),
            root,
        }
    }

    pub fn root(&self) -> &SysRoot {
        &self.root
    }

    /// Ändert die Optionen der Prozesserfassung, z. B. Kernel-Threads anzeigen.
    pub fn set_proc_options(&mut self, options: procs::ProcOptions) {
        self.procs.set_options(options);
    }

    /// Liest einen Snapshot. Raten beziehen sich auf den vorherigen Aufruf;
    /// beim ersten Aufruf sind sie 0.
    pub fn sample(&mut self) -> Snapshot {
        let now = Instant::now();
        let ts_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let mut gpus = self.gpu.sample(now);
        let scan_drm = !gpus.is_empty() || !self.root.is_system();
        let (mut processes, drm_totals) = self.procs.sample(now, scan_drm);
        // Merge per-process NVIDIA metrics from NVML when present.
        if !self.gpu.nvml_procs.is_empty() {
            for p in &mut processes {
                if let Some(nv) = self.gpu.nvml_procs.get(&p.pid) {
                    if let Some(pct) = nv.gpu_pct {
                        p.gpu_pct = Some(p.gpu_pct.map_or(pct, |cur| cur.max(pct)));
                    }
                    if let Some(mem) = nv.gpu_mem_bytes {
                        p.gpu_mem_bytes = Some(p.gpu_mem_bytes.unwrap_or(0) + mem);
                    }
                }
            }
        }
        // GPU utilisation:
        // - device-wide busy from idle residency (xe, i915) or gpu_busy_percent (amdgpu)
        // - per engine class from DRM fdinfo clients, matched by drm-pdev
        // The device value is never derived as 0 from empty client data.
        for g in &mut gpus {
            if g.suspended {
                continue;
            }
            let Some(pdev) = g.id.strip_prefix("gpu:") else {
                continue;
            };
            let device_busy = self.gpu.device_busy.get(&g.id).copied();
            if let Some(t) = drm_totals.get(&pdev.to_ascii_lowercase()) {
                if !t.engines.is_empty() {
                    g.engines = Some(drm::engine_list(&t.engines));
                }
                if g.enc_pct.is_none() {
                    g.enc_pct = t.enc_pct;
                }
                if g.dec_pct.is_none() {
                    g.dec_pct = t.dec_pct;
                }
                if g.util_pct.is_none() {
                    g.util_pct = device_busy.or(t.util_pct);
                }
                if g.vram_used_bytes.is_none() {
                    g.vram_used_bytes = t.vram_used_bytes;
                }
            } else if g.util_pct.is_none() {
                g.util_pct = device_busy;
            }
            // If the device-wide value exists it wins over amdgpu? amdgpu already set.
            if device_busy.is_some() && g.vendor == crate::model::GpuVendor::Intel {
                g.util_pct = device_busy;
            }
        }
        Snapshot {
            ts_ms,
            cpu: self.cpu.sample(now),
            mem: mem::read(&self.root),
            disks: self.disk.sample(now),
            nets: self.net.sample(now),
            gpus,
            fans: fans::read(&self.root),
            processes,
        }
    }
}

impl Default for Collector {
    fn default() -> Self {
        Self::new()
    }
}

// ---- Gemeinsame Hilfsfunktionen -------------------------------------------------

/// Reads a UTF-8 file into a reusable buffer, avoiding per-call allocations.
/// Returns `true` if the file was read successfully.
pub(crate) fn read_to_buf(path: impl AsRef<Path>, buf: &mut String) -> bool {
    use std::io::Read;
    buf.clear();
    let Ok(mut f) = fs::File::open(path) else {
        return false;
    };
    f.read_to_string(buf).is_ok()
}

pub(crate) fn read_trimmed(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(crate) fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read_trimmed(path)?.parse().ok()
}

pub(crate) fn read_i64(path: impl AsRef<Path>) -> Option<i64> {
    read_trimmed(path)?.parse().ok()
}

/// Einträge eines Verzeichnisses, alphabetisch sortiert. Fehlt es, ist die Liste leer.
pub(crate) fn list_dir(path: impl AsRef<Path>) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(path)
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Name des Symlink-Ziels, z. B. xe für device/driver.
pub(crate) fn link_name(path: impl AsRef<Path>) -> Option<String> {
    let target = fs::read_link(path).ok()?;
    target.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// hwmon-Verzeichnisse eines Geräts: dir/hwmon/hwmon*.
pub(crate) fn hwmon_dirs(dir: &Path) -> Vec<PathBuf> {
    list_dir(dir.join("hwmon"))
}

/// Alle hwmon-Geräte unter sys/class/hwmon.
pub(crate) fn all_hwmon(root: &SysRoot) -> Vec<PathBuf> {
    list_dir(root.sys.join("class/hwmon"))
}

/// Sekunden zwischen zwei Zeitpunkten, mindestens 1 ms.
pub(crate) fn elapsed_secs(prev: Instant, now: Instant) -> f64 {
    now.saturating_duration_since(prev).as_secs_f64().max(0.001)
}

pub(crate) fn pct(part: f64, whole: f64) -> f32 {
    if whole <= 0.0 {
        0.0
    } else {
        ((part / whole) * 100.0).clamp(0.0, 100.0) as f32
    }
}

/// Debug-Ausgabe für Fehler einzelner Collectoren.
pub(crate) fn debug_log(msg: &str) {
    #[cfg(debug_assertions)]
    eprintln!("tm-core: {msg}");
    #[cfg(not(debug_assertions))]
    let _ = msg;
}
