//! CPU-Auslastung, Modell, Takt, Temperatur, Kerne und Threads.

use std::collections::HashSet;
use std::fs;
use std::time::Instant;

use super::{
    all_hwmon, debug_log, file_name, list_dir, pct, read_i64, read_trimmed, read_u64, SysRoot,
};
use crate::model::CpuStats;

#[derive(Debug, Clone, Copy, Default)]
struct CpuTimes {
    idle: u64,
    total: u64,
}

impl CpuTimes {
    fn parse(fields: &[&str]) -> Option<Self> {
        let vals: Vec<u64> = fields
            .iter()
            .take(8)
            .map(|f| f.parse::<u64>().unwrap_or(0))
            .collect();
        if vals.len() < 4 {
            return None;
        }
        let idle = vals[3] + vals.get(4).copied().unwrap_or(0);
        let total = vals.iter().sum();
        Some(Self { idle, total })
    }

    fn usage_since(&self, prev: &Self) -> f32 {
        let total = self.total.saturating_sub(prev.total);
        let idle = self.idle.saturating_sub(prev.idle).min(total);
        pct((total - idle) as f64, total as f64)
    }
}

#[derive(Debug, Default)]
struct StatSample {
    total: Option<CpuTimes>,
    cores: Vec<(u32, CpuTimes)>,
}

fn parse_stat(text: &str) -> StatSample {
    let mut s = StatSample::default();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let Some(label) = it.next() else { continue };
        let Some(idx) = label.strip_prefix("cpu") else {
            continue;
        };
        let fields: Vec<&str> = it.collect();
        let Some(times) = CpuTimes::parse(&fields) else {
            continue;
        };
        if idx.is_empty() {
            s.total = Some(times);
        } else if let Ok(n) = idx.parse::<u32>() {
            s.cores.push((n, times));
        }
    }
    s.cores.sort_by_key(|(n, _)| *n);
    s
}

pub struct CpuCollector {
    root: SysRoot,
    prev: Option<StatSample>,
    model: Option<String>,
    cores: Option<u16>,
}

impl CpuCollector {
    pub fn new(root: SysRoot) -> Self {
        Self {
            root,
            prev: None,
            model: None,
            cores: None,
        }
    }

    pub fn sample(&mut self, _now: Instant) -> CpuStats {
        let stat = match fs::read_to_string(self.root.proc.join("stat")) {
            Ok(t) => parse_stat(&t),
            Err(e) => {
                debug_log(&format!("cpu: /proc/stat not readable: {e}"));
                StatSample::default()
            }
        };

        let (total_pct, per_core_pct): (Option<f32>, Vec<Option<f32>>) = match &self.prev {
            Some(prev) => {
                let total = match (stat.total, prev.total) {
                    (Some(cur), Some(p)) => cur.usage_since(&p),
                    _ => 0.0,
                };
                let per_core = stat
                    .cores
                    .iter()
                    .map(|(n, cur)| {
                        prev.cores
                            .iter()
                            .find(|(m, _)| m == n)
                            .map(|(_, p)| cur.usage_since(p))
                            .unwrap_or(0.0)
                    })
                    .collect::<Vec<_>>();
                (Some(total), per_core.into_iter().map(Some).collect())
            }
            None => (None, vec![None; stat.cores.len()]),
        };
        let threads_seen = stat.cores.len();
        self.prev = Some(stat);

        let cpuinfo = fs::read_to_string(self.root.proc.join("cpuinfo")).unwrap_or_default();
        if self.model.is_none() {
            self.model = Some(parse_model(&cpuinfo));
        }
        if self.cores.is_none() {
            self.cores = Some(count_cores(&cpuinfo, &self.root, threads_seen));
        }
        let threads = if threads_seen > 0 {
            threads_seen
        } else {
            cpuinfo
                .lines()
                .filter(|l| l.starts_with("processor"))
                .count()
        };

        CpuStats {
            id: "cpu".into(),
            model: self.model.clone().unwrap_or_default(),
            total_pct,
            per_core_pct,
            freq_mhz: read_freq(&self.root, &cpuinfo),
            temp_c: read_temp(&self.root),
            cores: self.cores.unwrap_or(0),
            threads: threads.min(u16::MAX as usize) as u16,
        }
    }
}

fn parse_model(cpuinfo: &str) -> String {
    for key in ["model name", "Model", "cpu model", "Processor", "Hardware"] {
        for line in cpuinfo.lines() {
            if let Some((k, v)) = line.split_once(':') {
                if k.trim() == key && !v.trim().is_empty() {
                    return v.trim().to_string();
                }
            }
        }
    }
    "Unknown CPU".into()
}

fn count_cores(cpuinfo: &str, root: &SysRoot, threads: usize) -> u16 {
    let mut pairs = HashSet::new();
    let mut physical = String::new();
    let mut core = None::<String>;
    let flush =
        |physical: &str, core: &mut Option<String>, pairs: &mut HashSet<(String, String)>| {
            if let Some(c) = core.take() {
                pairs.insert((physical.to_string(), c));
            }
        };
    for line in cpuinfo.lines() {
        if line.trim().is_empty() {
            flush(&physical, &mut core, &mut pairs);
            physical.clear();
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            match k.trim() {
                "physical id" => physical = v.trim().to_string(),
                "core id" => core = Some(v.trim().to_string()),
                _ => {}
            }
        }
    }
    flush(&physical, &mut core, &mut pairs);
    if !pairs.is_empty() {
        return pairs.len().min(u16::MAX as usize) as u16;
    }

    // Fallback: Topologie aus sysfs.
    let mut sys_pairs = HashSet::new();
    for cpu in list_dir(root.sys.join("devices/system/cpu")) {
        let name = file_name(&cpu);
        if !name
            .strip_prefix("cpu")
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()) && !n.is_empty())
        {
            continue;
        }
        if let Some(core_id) = read_trimmed(cpu.join("topology/core_id")) {
            let pkg = read_trimmed(cpu.join("topology/physical_package_id")).unwrap_or_default();
            sys_pairs.insert((pkg, core_id));
        }
    }
    if !sys_pairs.is_empty() {
        return sys_pairs.len().min(u16::MAX as usize) as u16;
    }
    threads.min(u16::MAX as usize) as u16
}

/// Mittlerer aktueller Takt aller CPUs in MHz; Fallback: "cpu MHz" aus cpuinfo.
fn read_freq(root: &SysRoot, cpuinfo: &str) -> Option<u32> {
    let mut sum = 0u64;
    let mut n = 0u64;
    for cpu in list_dir(root.sys.join("devices/system/cpu")) {
        let name = file_name(&cpu);
        if !name.starts_with("cpu") {
            continue;
        }
        if let Some(khz) = read_u64(cpu.join("cpufreq/scaling_cur_freq")) {
            sum += khz;
            n += 1;
        }
    }
    if let Some(avg) = sum.checked_div(n) {
        return Some((avg / 1000) as u32);
    }
    let mut sum = 0.0f64;
    let mut n = 0u32;
    for line in cpuinfo.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim() == "cpu MHz" {
                if let Ok(mhz) = v.trim().parse::<f64>() {
                    sum += mhz;
                    n += 1;
                }
            }
        }
    }
    (n > 0).then(|| (sum / f64::from(n)).round() as u32)
}

fn hwmon_temps(dir: &std::path::Path) -> Vec<(Option<String>, f32)> {
    let mut out = Vec::new();
    for f in list_dir(dir) {
        let name = file_name(&f);
        let Some(idx) = name
            .strip_prefix("temp")
            .and_then(|s| s.strip_suffix("_input"))
        else {
            continue;
        };
        if let Some(milli) = read_u64(&f) {
            let label = read_trimmed(dir.join(format!("temp{idx}_label")));
            out.push((label, milli as f32 / 1000.0));
        } else if let Some(milli) = read_i64(&f) {
            let label = read_trimmed(dir.join(format!("temp{idx}_label")));
            out.push((label, milli as f32 / 1000.0));
        }
    }
    out
}

fn read_temp(root: &SysRoot) -> Option<f32> {
    let hwmons = all_hwmon(root);
    let named = |want: &str| -> Vec<std::path::PathBuf> {
        hwmons
            .iter()
            .filter(|h| read_trimmed(h.join("name")).as_deref() == Some(want))
            .cloned()
            .collect()
    };

    for h in named("k10temp").into_iter().chain(named("zenpower")) {
        let temps = hwmon_temps(&h);
        for want in ["Tctl", "Tdie"] {
            if let Some((_, t)) = temps.iter().find(|(l, _)| l.as_deref() == Some(want)) {
                return Some(*t);
            }
        }
        if let Some((_, t)) = temps.first() {
            return Some(*t);
        }
    }
    for h in named("coretemp") {
        let temps = hwmon_temps(&h);
        if let Some((_, t)) = temps
            .iter()
            .find(|(l, _)| l.as_deref().is_some_and(|l| l.starts_with("Package id")))
        {
            return Some(*t);
        }
        if let Some((_, t)) = temps.first() {
            return Some(*t);
        }
    }
    None
}
