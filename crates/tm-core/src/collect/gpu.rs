//! GPUs über /sys/class/drm/card*/device (AMD, Intel) bzw. nvidia-smi (NVIDIA).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use super::{
    debug_log, elapsed_secs, file_name, hwmon_dirs, link_name, list_dir, read_i64, read_trimmed,
    read_u64, SysRoot,
};
use crate::model::{GpuStats, GpuVendor};

/// Bekannte PCI-Geräte-IDs (Vendor, Device) -> Name.
const KNOWN_GPUS: &[((u16, u16), &str)] = &[
    ((0x8086, 0xe20b), "Battlemage G21 (Arc B580)"),
    ((0x8086, 0xe20c), "Battlemage G21 (Arc B570)"),
    ((0x8086, 0xe211), "Battlemage G21 (Arc Pro B60)"),
    ((0x8086, 0xe212), "Battlemage G21 (Arc Pro B50)"),
    ((0x8086, 0x56a0), "Alchemist (Arc A770)"),
    ((0x8086, 0x56a1), "Alchemist (Arc A750)"),
    ((0x8086, 0x5690), "Alchemist (Arc A770M)"),
    ((0x1002, 0x744c), "Navi 31 (Radeon RX 7900 XTX)"),
    ((0x1002, 0x747e), "Navi 32 (Radeon RX 7800 XT)"),
    ((0x1002, 0x73bf), "Navi 21 (Radeon RX 6800 XT)"),
    ((0x10de, 0x2684), "AD102 (GeForce RTX 4090)"),
    ((0x10de, 0x2704), "AD103 (GeForce RTX 4080)"),
    ((0x10de, 0x2782), "AD104 (GeForce RTX 4070 Ti)"),
];

fn parse_hex_id(s: &str) -> Option<u16> {
    u16::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

fn vendor_of(id: u16) -> GpuVendor {
    match id {
        0x1002 => GpuVendor::Amd,
        0x8086 => GpuVendor::Intel,
        0x10de => GpuVendor::Nvidia,
        _ => GpuVendor::Other,
    }
}

fn vendor_name(v: GpuVendor) -> &'static str {
    match v {
        GpuVendor::Amd => "AMD",
        GpuVendor::Intel => "Intel",
        GpuVendor::Nvidia => "NVIDIA",
        GpuVendor::Other => "Unknown",
    }
}

fn gpu_name(vendor: GpuVendor, vendor_id: u16, device_id: Option<u16>) -> String {
    if let Some(dev) = device_id {
        if let Some((_, name)) = KNOWN_GPUS
            .iter()
            .find(|((v, d), _)| *v == vendor_id && *d == dev)
        {
            return (*name).to_string();
        }
        return format!("{} GPU ({vendor_id:04x}:{dev:04x})", vendor_name(vendor));
    }
    format!("{} GPU", vendor_name(vendor))
}

/// card0, card1, ... aber keine Connector-Einträge wie card0-HDMI-A-1.
fn is_card(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

#[derive(Debug, Clone, Copy)]
struct EnergySample {
    microjoules: u64,
    at: Instant,
}

pub struct GpuCollector {
    root: SysRoot,
    energy: HashMap<String, EnergySample>,
    idle: super::idle::IdleTracker,
    /// Device-wide busy percentage per GPU id from the last sample.
    pub(crate) device_busy: HashMap<String, f32>,
}

impl GpuCollector {
    pub fn new(root: SysRoot) -> Self {
        Self {
            root,
            energy: HashMap::new(),
            idle: super::idle::IdleTracker::default(),
            device_busy: HashMap::new(),
        }
    }

    pub fn sample(&mut self, now: Instant) -> Vec<GpuStats> {
        let drm = self.root.sys.join("class/drm");
        let mut out = Vec::new();
        let mut nvidia_cards = Vec::new();
        self.device_busy.clear();
        for card in list_dir(&drm) {
            let cname = file_name(&card);
            if !is_card(&cname) {
                continue;
            }
            let dev = card.join("device");
            let Some(vendor_id) = read_trimmed(dev.join("vendor")).and_then(|s| parse_hex_id(&s))
            else {
                continue;
            };
            let device_id = read_trimmed(dev.join("device")).and_then(|s| parse_hex_id(&s));
            let vendor = vendor_of(vendor_id);
            let pci = fs_pci_address(&dev).unwrap_or(cname.clone());
            let id = format!("gpu:{pci}");
            let driver = link_name(dev.join("driver"));

            let mut g = GpuStats {
                id: id.clone(),
                name: gpu_name(vendor, vendor_id, device_id),
                vendor,
                driver: driver.clone(),
                util_pct: None,
                vram_used_bytes: None,
                vram_total_bytes: None,
                clock_mhz: None,
                power_w: None,
                temp_c: None,
                enc_pct: None,
                dec_pct: None,
                engines: None,
            };
            match vendor {
                GpuVendor::Amd => self.read_amd(&dev, &mut g, now),
                // Intel device-wide busy is filled below from idle residency.
                GpuVendor::Intel => self.read_intel(&card, &dev, driver.as_deref(), &mut g, now),
                GpuVendor::Nvidia => nvidia_cards.push(out.len()),
                GpuVendor::Other => {}
            }
            if vendor == GpuVendor::Intel {
                let files = super::idle::residency_files(&card, &dev, driver.as_deref());
                if let Some(b) = self.idle.sample(&files, now) {
                    self.device_busy.insert(id.clone(), b);
                }
                if self.root.is_system() && driver.as_deref() == Some("xe") {
                    if let Some((used, total)) = super::xe_mem::query_vram(&pci) {
                        g.vram_used_bytes = Some(used);
                        g.vram_total_bytes = Some(total);
                    }
                }
            }
            if vendor == GpuVendor::Nvidia {
                // Werte kommen, falls möglich, von nvidia-smi.
            }
            out.push(g);
        }

        if !nvidia_cards.is_empty() && self.root.is_system() {
            if let Some(rows) = nvidia_smi() {
                for idx in nvidia_cards {
                    let pci = out[idx].id.trim_start_matches("gpu:").to_ascii_lowercase();
                    if let Some(row) = rows.iter().find(|r| r.pci == pci) {
                        row.apply(&mut out[idx]);
                    }
                }
            }
        }
        out.sort_by(|a, b| a.id.cmp(&b.id));
        out
    }

    fn read_amd(&mut self, dev: &Path, g: &mut GpuStats, now: Instant) {
        g.util_pct = read_u64(dev.join("gpu_busy_percent")).map(|v| (v as f32).clamp(0.0, 100.0));
        g.vram_used_bytes = read_u64(dev.join("mem_info_vram_used"));
        g.vram_total_bytes = read_u64(dev.join("mem_info_vram_total"));
        for h in hwmon_dirs(dev) {
            if g.temp_c.is_none() {
                g.temp_c = temp_by_label(&h, &["edge", "junction"]).or_else(|| first_temp(&h));
            }
            if g.power_w.is_none() {
                g.power_w = read_u64(h.join("power1_average"))
                    .or_else(|| read_u64(h.join("power1_input")))
                    .map(|uw| uw as f32 / 1_000_000.0);
            }
            if g.clock_mhz.is_none() {
                g.clock_mhz = read_u64(h.join("freq1_input")).map(|hz| (hz / 1_000_000) as u32);
            }
        }
        if g.power_w.is_none() {
            g.power_w = self.energy_power(&g.id.clone(), dev, now);
        }
    }

    fn read_intel(
        &mut self,
        card: &Path,
        dev: &Path,
        driver: Option<&str>,
        g: &mut GpuStats,
        now: Instant,
    ) {
        // VRAM: nur diskrete Karten haben lokalen Speicher. xe legt dafür aktuell
        // keine Größen in sysfs ab; mögliche Pfade werden trotzdem geprüft.
        // TODO: Fallback über drm-fdinfo (drm-resident-vram0 / drm-total-vram0),
        // erfordert Leserechte auf /proc/<pid>/fdinfo aller DRM-Clients.
        g.vram_total_bytes = first_u64(&[
            dev.join("mem_info_vram_total"),
            dev.join("tile0/vram0/total_bytes"),
            dev.join("lmem_total_bytes"),
        ]);
        g.vram_used_bytes = first_u64(&[
            dev.join("mem_info_vram_used"),
            dev.join("tile0/vram0/used_bytes"),
        ]);

        // Takt: xe unter device/tile*/gt*/freq0/act_freq bzw. gt/gt*/freq0/act_freq,
        // i915 unter gt_act_freq_mhz bzw. gt/gt0/rps_act_freq_mhz.
        let mut clocks = Vec::new();
        for base in [dev.to_path_buf(), card.to_path_buf()] {
            for tile in list_dir(&base) {
                if file_name(&tile).starts_with("tile") {
                    for gt in list_dir(&tile) {
                        if file_name(&gt).starts_with("gt") {
                            if let Some(f) = read_u64(gt.join("freq0/act_freq")) {
                                clocks.push(f);
                            }
                        }
                    }
                }
            }
            for gt in list_dir(base.join("gt")) {
                if let Some(f) = read_u64(gt.join("freq0/act_freq")) {
                    clocks.push(f);
                }
                if let Some(f) = read_u64(gt.join("rps_act_freq_mhz")) {
                    clocks.push(f);
                }
            }
            if let Some(f) = read_u64(base.join("gt_act_freq_mhz")) {
                clocks.push(f);
            }
        }
        g.clock_mhz = clocks.into_iter().max().map(|f| f as u32);
        let _ = driver;

        for h in hwmon_dirs(dev) {
            if g.temp_c.is_none() {
                g.temp_c = temp_by_label(&h, &["pkg"]).or_else(|| first_temp(&h));
            }
            if g.power_w.is_none() {
                g.power_w = read_u64(h.join("power1_average"))
                    .or_else(|| read_u64(h.join("power1_input")))
                    .map(|uw| uw as f32 / 1_000_000.0);
            }
        }
        if g.power_w.is_none() {
            g.power_w = self.energy_power(&g.id.clone(), dev, now);
        }
    }

    /// Leistung aus dem Energiezähler (energy*_input, bevorzugt Label "card").
    fn energy_power(&mut self, id: &str, dev: &Path, now: Instant) -> Option<f32> {
        let mut energy = None;
        'outer: for h in hwmon_dirs(dev) {
            let mut fallback = None;
            for f in list_dir(&h) {
                let name = file_name(&f);
                let Some(idx) = name
                    .strip_prefix("energy")
                    .and_then(|s| s.strip_suffix("_input"))
                else {
                    continue;
                };
                let Some(uj) = read_u64(&f) else { continue };
                if read_trimmed(h.join(format!("energy{idx}_label"))).as_deref() == Some("card") {
                    energy = Some(uj);
                    break 'outer;
                }
                if fallback.is_none() {
                    fallback = Some(uj);
                }
            }
            if fallback.is_some() {
                energy = fallback;
                break;
            }
        }
        let uj = energy?;
        // A constant zero counter means the driver could not read the telemetry.
        if uj == 0 {
            return None;
        }
        let prev = self.energy.insert(
            id.to_string(),
            EnergySample {
                microjoules: uj,
                at: now,
            },
        )?;
        let dt = elapsed_secs(prev.at, now);
        let delta = uj.checked_sub(prev.microjoules)?;
        Some((delta as f64 / 1_000_000.0 / dt) as f32)
    }
}

fn fs_pci_address(dev: &Path) -> Option<String> {
    let real = std::fs::canonicalize(dev).ok()?;
    let name = file_name(&real);
    // 0000:03:00.0
    (name.len() >= 7 && name.contains(':')).then_some(name)
}

fn first_u64(paths: &[PathBuf]) -> Option<u64> {
    paths.iter().find_map(read_u64)
}

fn first_temp(h: &Path) -> Option<f32> {
    list_dir(h).into_iter().find_map(|f| {
        let n = file_name(&f);
        (n.starts_with("temp") && n.ends_with("_input"))
            .then(|| read_i64(&f))
            .flatten()
            .map(|m| m as f32 / 1000.0)
    })
}

fn temp_by_label(h: &Path, labels: &[&str]) -> Option<f32> {
    for want in labels {
        for f in list_dir(h) {
            let n = file_name(&f);
            let Some(idx) = n
                .strip_prefix("temp")
                .and_then(|s| s.strip_suffix("_input"))
            else {
                continue;
            };
            let label = read_trimmed(h.join(format!("temp{idx}_label")));
            if label
                .as_deref()
                .is_some_and(|l| l.eq_ignore_ascii_case(want))
            {
                if let Some(m) = read_i64(&f) {
                    return Some(m as f32 / 1000.0);
                }
            }
        }
    }
    None
}

struct NvidiaRow {
    pci: String,
    name: String,
    driver: Option<String>,
    util: Option<f32>,
    mem_used: Option<u64>,
    mem_total: Option<u64>,
    clock: Option<u32>,
    power: Option<f32>,
    temp: Option<f32>,
    enc: Option<f32>,
    dec: Option<f32>,
}

impl NvidiaRow {
    fn apply(&self, g: &mut GpuStats) {
        if !self.name.is_empty() {
            g.name = self.name.clone();
        }
        if self.driver.is_some() {
            g.driver = self.driver.clone();
        }
        g.util_pct = self.util;
        g.vram_used_bytes = self.mem_used;
        g.vram_total_bytes = self.mem_total;
        g.clock_mhz = self.clock;
        g.power_w = self.power;
        g.temp_c = self.temp;
        g.enc_pct = self.enc;
        g.dec_pct = self.dec;
    }
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    s.trim().parse().ok()
}

/// Normalisiert "00000000:03:00.0" zu "0000:03:00.0".
fn normalize_pci(s: &str) -> String {
    let s = s.trim().to_ascii_lowercase();
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() == 3 {
        let domain = parts[0].trim_start_matches('0');
        let domain = format!("{domain:0>4}");
        format!("{domain}:{}:{}", parts[1], parts[2])
    } else {
        s
    }
}

fn parse_nvidia_csv(text: &str) -> Vec<NvidiaRow> {
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            let get = |i: usize| f.get(i).copied().unwrap_or("");
            let mib = |i: usize| num::<u64>(get(i)).map(|m| m * 1024 * 1024);
            NvidiaRow {
                pci: normalize_pci(get(0)),
                name: get(1).to_string(),
                driver: Some(get(2).to_string()).filter(|s| !s.is_empty() && s != "[N/A]"),
                util: num(get(3)),
                mem_used: mib(4),
                mem_total: mib(5),
                clock: num(get(6)),
                power: num(get(7)),
                temp: num(get(8)),
                enc: num(get(9)),
                dec: num(get(10)),
            }
        })
        .collect()
}

fn nvidia_smi() -> Option<Vec<NvidiaRow>> {
    let out = Command::new("nvidia-smi")
        .args([
            "--query-gpu=pci.bus_id,name,driver_version,utilization.gpu,memory.used,memory.total,clocks.gr,power.draw,temperature.gpu,utilization.encoder,utilization.decoder",
            "--format=csv,noheader,nounits",
        ])
        .output();
    match out {
        Ok(o) if o.status.success() => Some(parse_nvidia_csv(&String::from_utf8_lossy(&o.stdout))),
        Ok(_) => {
            debug_log("gpu: nvidia-smi reported an error");
            None
        }
        Err(_) => None,
    }
}
