//! Datenmodell der Messwerte, Prozesse und Dienste.
//!
//! `None` bedeutet, dass ein Wert nicht verfügbar ist (z. B. vom Treiber nicht
//! geliefert). Ein gemessener Wert von 0 bleibt `Some(0)`. Raten sind Byte pro Sekunde.
//! Geräte-IDs bleiben über Snapshots hinweg gleich, damit die UI ihren Verlauf
//! Geräte zuordnen kann.

use serde::{Deserialize, Serialize};

/// Ein vollständiger Messstand des Systems.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    /// Zeitstempel in Millisekunden seit Unix-Epoch (UTC).
    pub ts_ms: u64,
    pub cpu: CpuStats,
    pub mem: MemStats,
    pub disks: Vec<DiskStats>,
    pub nets: Vec<NetStats>,
    pub gpus: Vec<GpuStats>,
    pub fans: Vec<FanStats>,
    pub processes: Vec<ProcInfo>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CpuStats {
    /// `cpu`
    pub id: String,
    pub model: String,
    /// Total utilisation in percent (0-100). `None` on the first tick, because
    /// a rate needs two samples.
    pub total_pct: Option<f32>,
    /// Utilisation per logical thread in percent (0-100). `None` on the first tick.
    pub per_core_pct: Vec<Option<f32>>,
    pub freq_mhz: Option<u32>,
    pub temp_c: Option<f32>,
    /// Physische Kerne.
    pub cores: u16,
    pub threads: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemStats {
    /// `mem`
    pub id: String,
    pub used_bytes: u64,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub swap_used_bytes: u64,
    pub swap_total_bytes: u64,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum DiskKind {
    Nvme,
    Sata,
    Usb,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiskStats {
    /// z. B. `disk:nvme0n1`, `disk:sda`
    pub id: String,
    /// Kernelname, z. B. `nvme0n1`
    pub name: String,
    pub model: String,
    pub kind: DiskKind,
    /// Bytes per second. `None` on the first tick.
    pub read_bps: Option<u64>,
    /// Bytes per second. `None` on the first tick.
    pub write_bps: Option<u64>,
    /// Active time in percent (0-100). `None` on the first tick.
    pub busy_pct: Option<f32>,
    pub temp_c: Option<f32>,
    pub capacity_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum NetKind {
    Wired,
    Wifi,
    Tailscale,
    Vpn,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NetStats {
    /// z. B. `net:enp4s0`, `net:tailscale0`
    pub id: String,
    pub iface: String,
    pub kind: NetKind,
    /// Received bytes per second (bytes, not bits). `None` on the first tick.
    pub rx_bps: Option<u64>,
    /// Sent bytes per second (bytes, not bits). `None` on the first tick.
    pub tx_bps: Option<u64>,
    pub ipv4: Option<String>,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum GpuVendor {
    Amd,
    Intel,
    Nvidia,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GpuStats {
    /// PCI-Adresse, z. B. `gpu:0000:03:00.0`
    pub id: String,
    pub name: String,
    pub vendor: GpuVendor,
    pub driver: Option<String>,
    pub util_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    pub clock_mhz: Option<u32>,
    pub power_w: Option<f32>,
    pub temp_c: Option<f32>,
    pub enc_pct: Option<f32>,
    pub dec_pct: Option<f32>,
    /// Utilisation per engine class, if the driver or the DRM clients provide it.
    /// `util_pct` is the maximum across these classes.
    #[serde(default)]
    pub engines: Option<Vec<EngineUtil>>,
    /// Memory clock in MHz (amdgpu `pp_dpm_mclk`, NVIDIA NVML).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mem_clock_mhz: Option<u32>,
    /// Shared/GTT memory used in bytes (amdgpu `mem_info_gtt_used`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gtt_used_bytes: Option<u64>,
    /// Shared/GTT memory total in bytes (amdgpu `mem_info_gtt_total`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gtt_total_bytes: Option<u64>,
    /// GPU fan speed in RPM (hwmon `fan1_input`, NVIDIA NVML).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_rpm: Option<u32>,
    /// GPU fan speed in percent (NVIDIA NVML, hwmon `pwm1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fan_pct: Option<f32>,
    /// True when the GPU is runtime-suspended (PCI `power/runtime_status` != `"active"`).
    /// When true, all telemetry fields are left `None` to avoid waking the dGPU.
    #[serde(default, skip_serializing_if = "is_false")]
    pub suspended: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// GPU engine class.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum EngineClass {
    Render,
    Compute,
    Copy,
    /// Video decode.
    Video,
    /// Video enhance / encode.
    VideoEnhance,
    #[serde(untagged)]
    Other(String),
}

/// Utilisation of one engine class in percent (0-100).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EngineUtil {
    pub class: EngineClass,
    pub util_pct: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FanStats {
    /// z. B. `fan:hwmon2/fan1`
    pub id: String,
    pub label: String,
    pub rpm: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProcInfo {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    pub cmdline: String,
    pub user: Option<String>,
    /// Gruppierung als Anwendung, ermittelt aus Cgroups (`app-*.scope`), Flatpak
    /// oder `.desktop`-Dateien. Systemprozesse haben meist `None`.
    /// Die Liste ist flach; den Prozessbaum baut die UI über `ppid`.
    pub app_id: Option<String>,
    /// Share of the total CPU capacity in percent (0-100, Windows style:
    /// 100 % = all logical threads of the CPU busy). `None` on the first tick
    /// and for processes that did not exist in the previous sample.
    pub cpu_pct: Option<f32>,
    /// Memory in bytes: proportional set size (PSS) from `smaps_rollup` when
    /// readable, otherwise resident set size (RSS). PSS splits shared pages
    /// between the processes that share them, so summing it over an app group
    /// does not count shared pages twice.
    pub mem_bytes: u64,
    pub swap_bytes: u64,
    /// Read and write combined, in bytes per second. `None` when
    /// `/proc/<pid>/io` is not readable (processes of other users) and on the
    /// first tick.
    pub disk_bps: Option<u64>,
    pub gpu_pct: Option<f32>,
    pub gpu_mem_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum ServiceScope {
    System,
    User,
}

#[derive(Debug, Clone, Copy, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum ServiceFilter {
    Running,
    Failed,
    Stopped,
    Disabled,
}

/// Typ einer systemd-Unit, abgeleitet aus der Endung des Namens.
#[derive(Debug, Clone, Copy, Default, Eq, Hash, Serialize, Deserialize, PartialEq)]
pub enum UnitKind {
    #[default]
    Service,
    Socket,
    Timer,
    Other,
}

impl UnitKind {
    /// Bestimmt den Typ anhand der Endung des Unit-Namens.
    pub fn from_name(name: &str) -> Self {
        if name.ends_with(".service") {
            Self::Service
        } else if name.ends_with(".socket") {
            Self::Socket
        } else if name.ends_with(".timer") {
            Self::Timer
        } else {
            Self::Other
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ServiceInfo {
    pub name: String,
    pub description: String,
    /// systemd `ActiveState`, z. B. `active`, `inactive`, `failed`.
    pub active_state: String,
    /// systemd `SubState`, z. B. `running`, `dead`.
    pub sub_state: String,
    /// systemd `UnitFileState`, z. B. `enabled`, `disabled`, `static`.
    pub unit_file_state: String,
    pub pid: Option<i32>,
    pub mem_bytes: Option<u64>,
    /// Typ der Unit; fehlt das Feld in älteren JSON-Daten, gilt Service.
    #[serde(default)]
    pub kind: UnitKind,
}

impl ServiceInfo {
    /// Prüft einen Filter. Die Filter können sich überschneiden: Ein deaktivierter
    /// Dienst kann gleichzeitig gestoppt sein oder manuell gestartet laufen.
    ///
    /// - `Running`: `sub_state == "running"`
    /// - `Failed`: `active_state == "failed"`
    /// - `Stopped`: `active_state == "inactive"`
    /// - `Disabled`: `unit_file_state == "disabled"`
    pub fn matches(&self, filter: ServiceFilter) -> bool {
        match filter {
            ServiceFilter::Running => self.sub_state == "running",
            ServiceFilter::Failed => self.active_state == "failed",
            ServiceFilter::Stopped => self.active_state == "inactive",
            ServiceFilter::Disabled => self.unit_file_state == "disabled",
        }
    }
}

impl Snapshot {
    /// Serialisiert den Snapshot als eingerücktes JSON.
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    /// Liest einen Snapshot aus JSON, zum Beispiel die Fixture für UI-Tests.
    pub fn from_json(json: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(json)
    }
}

/// Time window for [crate::Sampler::history].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HistoryWindow {
    /// Last 1 minute.
    M1,
    /// Last 5 minutes.
    M5,
    /// Last 15 minutes.
    M15,
}

impl HistoryWindow {
    /// Duration covered by this window.
    pub fn duration(self) -> std::time::Duration {
        match self {
            HistoryWindow::M1 => std::time::Duration::from_secs(60),
            HistoryWindow::M5 => std::time::Duration::from_secs(300),
            HistoryWindow::M15 => std::time::Duration::from_secs(900),
        }
    }
}

/// Device-level snapshot stored in the sampler history ring buffer (without per-process list).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistorySample {
    /// Timestamp in milliseconds since Unix epoch (UTC).
    pub ts_ms: u64,
    pub cpu: CpuStats,
    pub mem: MemStats,
    pub disks: Vec<DiskStats>,
    pub nets: Vec<NetStats>,
    pub gpus: Vec<GpuStats>,
    pub fans: Vec<FanStats>,
}

impl From<&Snapshot> for HistorySample {
    fn from(s: &Snapshot) -> Self {
        Self {
            ts_ms: s.ts_ms,
            cpu: s.cpu.clone(),
            mem: s.mem.clone(),
            disks: s.disks.clone(),
            nets: s.nets.clone(),
            gpus: s.gpus.clone(),
            fans: s.fans.clone(),
        }
    }
}

/// Detailed metadata for a single process, read on demand from `/proc/<pid>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcDetails {
    pub pid: i32,
    pub ppid: i32,
    pub name: String,
    /// Single-character Linux process state from `/proc/<pid>/stat` (e.g. `R`, `S`, `D`, `Z`, `T`).
    pub state: String,
    /// Command line arguments split on NUL bytes.
    #[serde(default)]
    pub cmdline: Vec<String>,
    /// Executable path (`/proc/<pid>/exe`), or `None` if unreadable.
    #[serde(default)]
    pub exe: Option<std::path::PathBuf>,
    /// Current working directory (`/proc/<pid>/cwd`), or `None` if unreadable.
    #[serde(default)]
    pub cwd: Option<std::path::PathBuf>,
    pub uid: u32,
    /// Resolved user name for `uid`, if available.
    #[serde(default)]
    pub user: Option<String>,
    pub threads: u32,
    /// Number of open file descriptors in `/proc/<pid>/fd`, or `None` if unreadable.
    #[serde(default)]
    pub open_fds: Option<usize>,
    /// Process start time in seconds since Unix epoch (UTC).
    #[serde(default)]
    pub start_time_unix: Option<u64>,
    /// Scheduling nice value (`-20..=19`).
    pub nice: i32,
    /// cgroup v2 path from `/proc/<pid>/cgroup`, if present.
    #[serde(default)]
    pub cgroup: Option<String>,
    /// Systemd unit name extracted from the cgroup path, if any.
    #[serde(default)]
    pub unit: Option<String>,
}

/// Transport protocol of a process socket.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SocketProto {
    Tcp,
    Tcp6,
    Udp,
    Udp6,
}

/// A TCP or UDP socket owned by a process.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProcSocket {
    pub proto: SocketProto,
    /// Local address and port, e.g. `192.0.2.10:443` or `[2001:db8::1]:8080`.
    pub local_addr: String,
    /// Remote address and port.
    pub remote_addr: String,
    /// Decoded Linux socket state, e.g. `ESTABLISHED`, `LISTEN`, `CLOSE`.
    pub state: String,
    pub inode: u64,
}

/// Source of an autostart entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutostartSource {
    XdgUser,
    XdgSystem,
    SystemdUser,
}

/// An autostart application or user service.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutostartEntry {
    /// Stable identifier: `xdg:<filename.desktop>` or `systemd-user:<unit>`.
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub exec: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    pub source: AutostartSource,
    pub enabled: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub only_show_in: Vec<String>,
    #[serde(default)]
    pub not_show_in: Vec<String>,
    /// Effective file path for XDG entries (user override if present, otherwise system file).
    #[serde(default)]
    pub path: Option<std::path::PathBuf>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engine_class_serialises_lowercase() {
        assert_eq!(
            serde_json::to_string(&EngineClass::VideoEnhance).unwrap(),
            "\"videoenhance\""
        );
        assert_eq!(
            serde_json::to_string(&EngineClass::Compute).unwrap(),
            "\"compute\""
        );
        assert_eq!(
            serde_json::to_string(&EngineClass::Other("foo".into())).unwrap(),
            "\"foo\""
        );
        let c: EngineClass = serde_json::from_str("\"render\"").unwrap();
        assert_eq!(c, EngineClass::Render);
    }

    #[test]
    fn gpu_stats_without_engines_field_still_parses() {
        let json = r#"{"id":"gpu:x","name":"n","vendor":"Intel","driver":null,"util_pct":null,"vram_used_bytes":null,"vram_total_bytes":null,"clock_mhz":null,"power_w":null,"temp_c":null,"enc_pct":null,"dec_pct":null}"#;
        let g: GpuStats = serde_json::from_str(json).unwrap();
        assert_eq!(g.engines, None);
    }
}
