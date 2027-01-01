//! Laufwerke: Durchsatz und Auslastung aus /proc/diskstats, Modell, Typ,
//! Kapazität und Temperatur aus /sys/block.

use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::time::Instant;

use super::{
    debug_log, elapsed_secs, file_name, hwmon_dirs, list_dir, pct, read_trimmed, read_u64, SysRoot,
};
use crate::model::{DiskKind, DiskStats};

const SECTOR: u64 = 512;

#[derive(Debug, Clone, Copy)]
struct Counters {
    read_sectors: u64,
    write_sectors: u64,
    io_ticks_ms: u64,
}

fn parse_diskstats(text: &str) -> Vec<(String, Counters)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        // major minor name reads merged sectors_read ms ... sectors_written ... io_ticks
        if f.len() < 13 {
            continue;
        }
        let num = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        out.push((
            f[2].to_string(),
            Counters {
                read_sectors: num(5),
                write_sectors: num(9),
                io_ticks_ms: num(12),
            },
        ));
    }
    out
}

fn digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn letters(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_lowercase())
}

/// Ganze Geräte, keine Partitionen, keine loop/zram/dm/ram/sr-Geräte.
pub(crate) fn is_whole_disk(name: &str) -> bool {
    if let Some(rest) = name.strip_prefix("nvme") {
        // nvme0n1, nicht nvme0n1p1
        if let Some((ctrl, ns)) = rest.split_once('n') {
            return digits(ctrl) && digits(ns);
        }
        return false;
    }
    if let Some(rest) = name.strip_prefix("mmcblk") {
        return digits(rest);
    }
    for prefix in ["sd", "hd", "vd", "xvd"] {
        if let Some(rest) = name.strip_prefix(prefix) {
            return letters(rest);
        }
    }
    false
}

pub struct DiskCollector {
    root: SysRoot,
    prev: Option<(Instant, HashMap<String, Counters>)>,
}

impl DiskCollector {
    pub fn new(root: SysRoot) -> Self {
        Self { root, prev: None }
    }

    pub fn sample(&mut self, now: Instant) -> Vec<DiskStats> {
        let text = match fs::read_to_string(self.root.proc.join("diskstats")) {
            Ok(t) => t,
            Err(e) => {
                debug_log(&format!("disk: /proc/diskstats not readable: {e}"));
                String::new()
            }
        };
        let block = self.root.sys.join("block");
        let current: Vec<(String, Counters)> = parse_diskstats(&text)
            .into_iter()
            .filter(|(name, _)| is_whole_disk(name) && block.join(name).is_dir())
            .collect();

        let mut out = Vec::new();
        for (name, c) in &current {
            let (read_bps, write_bps, busy_pct) = match &self.prev {
                Some((t0, prev)) => match prev.get(name) {
                    Some(p) => {
                        let dt = elapsed_secs(*t0, now);
                        let rd = c.read_sectors.saturating_sub(p.read_sectors) * SECTOR;
                        let wr = c.write_sectors.saturating_sub(p.write_sectors) * SECTOR;
                        let busy = c.io_ticks_ms.saturating_sub(p.io_ticks_ms) as f64;
                        (
                            Some((rd as f64 / dt).round() as u64),
                            Some((wr as f64 / dt).round() as u64),
                            Some(pct(busy, dt * 1000.0)),
                        )
                    }
                    None => (None, None, None),
                },
                None => (None, None, None),
            };
            let dir = block.join(name);
            out.push(DiskStats {
                id: format!("disk:{name}"),
                name: name.clone(),
                model: read_model(&dir, name),
                kind: disk_kind(&dir, name),
                read_bps,
                write_bps,
                busy_pct,
                temp_c: read_temp(&dir),
                capacity_bytes: read_u64(dir.join("size")).map(|s| s * SECTOR),
            });
        }

        self.prev = Some((now, current.into_iter().collect()));
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }
}

fn read_model(dir: &Path, name: &str) -> String {
    read_trimmed(dir.join("device/model"))
        .or_else(|| read_trimmed(dir.join("device/name")))
        .unwrap_or_else(|| name.to_string())
}

fn disk_kind(dir: &Path, name: &str) -> DiskKind {
    if name.starts_with("nvme") {
        return DiskKind::Nvme;
    }
    if read_trimmed(dir.join("removable")).as_deref() == Some("1") {
        return DiskKind::Usb;
    }
    // Transport über den Gerätepfad, z. B. .../usb1/1-1/... oder .../ata2/...
    let real = fs::canonicalize(dir.join("device")).unwrap_or_default();
    let path = real.to_string_lossy();
    if path
        .split('/')
        .any(|c| c.starts_with("usb") && digits(&c[3..]))
    {
        return DiskKind::Usb;
    }
    if name.starts_with("sd") || name.starts_with("hd") {
        return DiskKind::Sata;
    }
    DiskKind::Other
}

fn read_temp(dir: &Path) -> Option<f32> {
    // NVMe: hwmon hängt am Controller, auf den device zeigt. SATA: drivetemp am SCSI-Gerät.
    let candidates = hwmon_dirs(&dir.join("device"));
    for h in candidates {
        let name = read_trimmed(h.join("name")).unwrap_or_default();
        if !(name == "nvme" || name == "drivetemp" || name.is_empty()) {
            continue;
        }
        // Bevorzugt Sensor mit Label "Composite".
        let mut first = None;
        for f in list_dir(&h) {
            let fname = file_name(&f);
            let Some(idx) = fname
                .strip_prefix("temp")
                .and_then(|s| s.strip_suffix("_input"))
            else {
                continue;
            };
            let Some(milli) = super::read_i64(&f) else {
                continue;
            };
            let t = milli as f32 / 1000.0;
            if read_trimmed(h.join(format!("temp{idx}_label"))).as_deref() == Some("Composite") {
                return Some(t);
            }
            if first.is_none() {
                first = Some(t);
            }
        }
        if first.is_some() {
            return first;
        }
    }
    None
}
