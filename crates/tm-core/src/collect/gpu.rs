//! GPU collector via `/sys/class/drm/card*/device` (amdgpu, Intel xe/i915,
//! Nouveau) and runtime NVML (`libnvidia-ml.so.1`) with `nvidia-smi` fallback.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Instant;

use super::procs::ProcGpu;
use super::{
    debug_log, elapsed_secs, file_name, hwmon_dirs, link_name, list_dir, read_i64, read_trimmed,
    read_u64, SysRoot,
};
use crate::model::{GpuStats, GpuVendor};

/// Built-in fallback table for common GPU PCI IDs when `pci.ids` is absent.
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
    ((0x1002, 0x7590), "Navi 44 (Radeon RX 9060 XT)"),
    ((0x1002, 0x7550), "Navi 48 (Radeon RX 9070 XT)"),
    ((0x10de, 0x2684), "AD102 (GeForce RTX 4090)"),
    ((0x10de, 0x2704), "AD103 (GeForce RTX 4080)"),
    ((0x10de, 0x2782), "AD104 (GeForce RTX 4070 Ti)"),
    ((0x10de, 0x2b85), "GB202 (GeForce RTX 5090)"),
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

fn gpu_name(
    vendor: GpuVendor,
    vendor_id: u16,
    device_id: Option<u16>,
    use_pci_ids: bool,
) -> String {
    if let Some(dev) = device_id {
        if let Some((_, name)) = KNOWN_GPUS
            .iter()
            .find(|((v, d), _)| *v == vendor_id && *d == dev)
        {
            return (*name).to_string();
        }
        if use_pci_ids {
            if let Some(name) = super::pci_ids::lookup(vendor_id, dev) {
                return name.to_string();
            }
        }
        return format!("{} GPU ({vendor_id:04x}:{dev:04x})", vendor_name(vendor));
    }
    format!("{} GPU", vendor_name(vendor))
}

/// Matches `card0`, `card1`, ... but excludes connector entries like `card0-HDMI-A-1`.
fn is_card(name: &str) -> bool {
    name.strip_prefix("card")
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// Parses the active clock (marked with `*`) from amdgpu `pp_dpm_sclk` / `pp_dpm_mclk`.
/// Example line: `1: 1850Mhz *` -> `Some(1850)`.
pub(crate) fn parse_pp_dpm_active_mhz(text: &str) -> Option<u32> {
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.ends_with('*') {
            continue;
        }
        let body = trimmed.trim_end_matches('*').trim();
        let after_colon = body.split_once(':').map_or(body, |(_, r)| r).trim();
        let digits: String = after_colon
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(mhz) = digits.parse::<u32>() {
            return Some(mhz);
        }
    }
    None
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
    /// Per-process GPU metrics obtained from NVML on the last sample.
    pub(crate) nvml_procs: HashMap<i32, ProcGpu>,
}

impl GpuCollector {
    pub fn new(root: SysRoot) -> Self {
        Self {
            root,
            energy: HashMap::new(),
            idle: super::idle::IdleTracker::default(),
            device_busy: HashMap::new(),
            nvml_procs: HashMap::new(),
        }
    }

    pub fn sample(&mut self, now: Instant) -> Vec<GpuStats> {
        let drm = self.root.sys.join("class/drm");
        let mut out = Vec::new();
        let mut nvidia_cards = Vec::new();
        self.device_busy.clear();
        self.nvml_procs.clear();
        let use_pci_ids = self.root.is_system();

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
            let pci = fs_pci_address(&dev)
                .map(|p| normalize_pci(&p))
                .unwrap_or(cname.clone());
            let id = format!("gpu:{pci}");
            let driver = link_name(dev.join("driver"));

            let mut g = GpuStats {
                id: id.clone(),
                name: gpu_name(vendor, vendor_id, device_id, use_pci_ids),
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
                mem_clock_mhz: None,
                gtt_used_bytes: None,
                gtt_total_bytes: None,
                fan_rpm: None,
                fan_pct: None,
                suspended: false,
            };

            // Never wake a runtime-suspended dGPU: skip all sysfs, hwmon,
            // idle-residency, DRM ioctl, and NVML reads when runtime_status != "active".
            if is_runtime_suspended(&self.root, &dev, &pci) {
                g.suspended = true;
                out.push(g);
                continue;
            }

            match vendor {
                GpuVendor::Amd => self.read_amd(&dev, &mut g, now),
                GpuVendor::Intel => self.read_intel(&card, &dev, driver.as_deref(), &mut g, now),
                GpuVendor::Nvidia => {
                    if driver.as_deref() == Some("nouveau") {
                        self.read_nouveau(&dev, &mut g, now);
                    } else {
                        nvidia_cards.push(out.len());
                    }
                }
                GpuVendor::Other => self.read_generic_hwmon(&dev, &mut g, now),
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
            out.push(g);
        }

        if !nvidia_cards.is_empty() && self.root.is_system() {
            if let Some(nvml) = super::nvml::sample() {
                for idx in &nvidia_cards {
                    let pci = out[*idx].id.trim_start_matches("gpu:").to_ascii_lowercase();
                    if let Some(dev) = nvml.devices.iter().find(|d| d.pci == pci) {
                        dev.apply(&mut out[*idx]);
                    }
                }
                self.nvml_procs = nvml.procs;
            } else if let Some(rows) = nvidia_smi() {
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

    // Note: never read `pcie_bw` on amdgpu — the kernel blocks for ~1 s per read.
    fn read_amd(&mut self, dev: &Path, g: &mut GpuStats, now: Instant) {
        g.util_pct = read_u64(dev.join("gpu_busy_percent")).map(|v| (v as f32).clamp(0.0, 100.0));
        g.vram_used_bytes = read_u64(dev.join("mem_info_vram_used"));
        g.vram_total_bytes = read_u64(dev.join("mem_info_vram_total"));
        g.gtt_used_bytes = read_u64(dev.join("mem_info_gtt_used"));
        g.gtt_total_bytes = read_u64(dev.join("mem_info_gtt_total"));

        g.clock_mhz =
            read_trimmed(dev.join("pp_dpm_sclk")).and_then(|s| parse_pp_dpm_active_mhz(&s));
        g.mem_clock_mhz =
            read_trimmed(dev.join("pp_dpm_mclk")).and_then(|s| parse_pp_dpm_active_mhz(&s));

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
            if g.mem_clock_mhz.is_none() {
                g.mem_clock_mhz = read_u64(h.join("freq2_input")).map(|hz| (hz / 1_000_000) as u32);
            }
            read_hwmon_fan(&h, g);
        }
        if g.power_w.is_none() {
            g.power_w = self.energy_power(&g.id.clone(), dev, now);
        }
    }

    fn read_nouveau(&mut self, dev: &Path, g: &mut GpuStats, now: Instant) {
        self.read_generic_hwmon(dev, g, now);
    }

    fn read_generic_hwmon(&mut self, dev: &Path, g: &mut GpuStats, now: Instant) {
        for h in hwmon_dirs(dev) {
            if g.temp_c.is_none() {
                g.temp_c = first_temp(&h);
            }
            if g.power_w.is_none() {
                g.power_w = read_u64(h.join("power1_average"))
                    .or_else(|| read_u64(h.join("power1_input")))
                    .map(|uw| uw as f32 / 1_000_000.0);
            }
            if g.clock_mhz.is_none() {
                g.clock_mhz = read_u64(h.join("freq1_input")).map(|hz| (hz / 1_000_000) as u32);
            }
            read_hwmon_fan(&h, g);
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
        // VRAM: discrete Intel GPUs expose lmem (i915) or tile*/vram* (xe/multi-tile).
        let (tile_used, tile_total) = sum_intel_tile_vram(dev);
        g.vram_total_bytes = first_u64(&[
            dev.join("mem_info_vram_total"),
            dev.join("lmem_total_bytes"),
        ])
        .or(tile_total);
        g.vram_used_bytes =
            first_u64(&[dev.join("mem_info_vram_used"), dev.join("lmem_used_bytes")]).or(tile_used);

        // Clocks: xe exposes device/tile*/gt*/freq0/act_freq or gt/gt*/freq0/act_freq;
        // i915 exposes gt_act_freq_mhz or gt/gt*/rps_act_freq_mhz.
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
            read_hwmon_fan(&h, g);
        }
        if g.power_w.is_none() {
            g.power_w = self.energy_power(&g.id.clone(), dev, now);
        }
    }

    /// Power derived from hwmon energy counters (`energy*_input`, preferring label `card`).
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

fn sum_intel_tile_vram(dev: &Path) -> (Option<u64>, Option<u64>) {
    let mut used = 0u64;
    let mut total = 0u64;
    let mut has_used = false;
    let mut has_total = false;
    for tile in list_dir(dev) {
        if !file_name(&tile).starts_with("tile") {
            continue;
        }
        for sub in list_dir(&tile) {
            if !file_name(&sub).starts_with("vram") {
                continue;
            }
            if let Some(u) = read_u64(sub.join("used_bytes")) {
                used += u;
                has_used = true;
            }
            if let Some(t) = read_u64(sub.join("total_bytes")) {
                total += t;
                has_total = true;
            }
        }
    }
    (has_used.then_some(used), has_total.then_some(total))
}

fn read_hwmon_fan(h: &Path, g: &mut GpuStats) {
    if g.fan_rpm.is_none() {
        g.fan_rpm = read_u64(h.join("fan1_input")).map(|v| v as u32);
    }
    if g.fan_pct.is_none() {
        g.fan_pct =
            read_u64(h.join("pwm1")).map(|p| ((p as f32) / 255.0 * 100.0).clamp(0.0, 100.0));
    }
}

/// Returns `true` if the PCI device has a `power/runtime_status` file whose
/// value is anything other than `"active"` (e.g. `"suspended"`, `"suspending"`).
fn is_runtime_suspended(root: &SysRoot, dev: &Path, pci: &str) -> bool {
    let pci_status = root
        .sys
        .join("bus/pci/devices")
        .join(pci)
        .join("power/runtime_status");
    let status =
        read_trimmed(&pci_status).or_else(|| read_trimmed(dev.join("power/runtime_status")));
    status.is_some_and(|s| s != "active")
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
    mem_clock: Option<u32>,
    power: Option<f32>,
    temp: Option<f32>,
    enc: Option<f32>,
    dec: Option<f32>,
    fan_pct: Option<f32>,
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
        g.mem_clock_mhz = self.mem_clock;
        g.power_w = self.power;
        g.temp_c = self.temp;
        g.enc_pct = self.enc;
        g.dec_pct = self.dec;
        g.fan_pct = self.fan_pct;
    }
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    s.trim().parse().ok()
}

/// Normalises `"00000000:03:00.0"` or `"0000:03:00.0"` to lowercase `"0000:03:00.0"`.
pub(crate) fn normalize_pci(s: &str) -> String {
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
                mem_clock: num(get(7)),
                power: num(get(8)),
                temp: num(get(9)),
                enc: num(get(10)),
                dec: num(get(11)),
                fan_pct: num(get(12)),
            }
        })
        .collect()
}

fn nvidia_smi() -> Option<Vec<NvidiaRow>> {
    let out = Command::new("nvidia-smi")
        .args([
            "--query-gpu=pci.bus_id,name,driver_version,utilization.gpu,memory.used,memory.total,clocks.gr,clocks.mem,power.draw,temperature.gpu,utilization.encoder,utilization.decoder,fan.speed",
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_pp_dpm_active_clock() {
        let sclk = "0: 500Mhz 
1: 1850Mhz *
2: 2450Mhz 
";
        assert_eq!(parse_pp_dpm_active_mhz(sclk), Some(1850));
        assert_eq!(
            parse_pp_dpm_active_mhz(
                "0: 500Mhz
"
            ),
            None
        );
    }

    #[test]
    fn normalizes_pci_addresses() {
        assert_eq!(normalize_pci("00000000:0A:00.0"), "0000:0a:00.0");
        assert_eq!(normalize_pci("0000:03:00.0"), "0000:03:00.0");
    }
}
