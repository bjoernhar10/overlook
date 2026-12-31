//! GPU-Nutzung pro Prozess über DRM-fdinfo (/proc/<pid>/fdinfo/<fd>).

use std::collections::{HashMap, HashSet};
use std::fs;

use super::procs::ProcGpu;
use super::{list_dir, SysRoot};

/// Über alle DRM-Clients summierte Werte einer GPU.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct GpuTotals {
    /// Summe der Engine-Auslastung aller Clients, auf 100 % begrenzt. None beim ersten Tick.
    pub util_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
}

#[derive(Debug, Default)]
struct Client {
    pdev: Option<String>,
    engines: HashMap<String, u64>,
    mem: Option<u64>,
}

/// Schlüssel zur Deduplizierung: gleicher Client, der über mehrere fds
/// sichtbar ist, zählt nur einmal.
type ClientKey = (String, String);

fn parse_size(v: &str) -> Option<u64> {
    let mut it = v.split_whitespace();
    let n: u64 = it.next()?.parse().ok()?;
    let mult = match it.next().map(|u| u.to_ascii_lowercase()).as_deref() {
        None | Some("b") => 1,
        Some("kib") => 1024,
        Some("mib") => 1024 * 1024,
        Some("gib") => 1024 * 1024 * 1024,
        _ => return None,
    };
    Some(n * mult)
}

fn parse_fdinfo(text: &str) -> Option<(ClientKey, Client)> {
    let mut driver = None;
    let mut client_id = None;
    let mut c = Client::default();
    let mut resident: Option<u64> = None;
    let mut total: Option<u64> = None;
    let mut memory: Option<u64> = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let v = v.trim();
        if k == "drm-driver" {
            driver = Some(v.to_string());
        } else if k == "drm-client-id" {
            client_id = Some(v.to_string());
        } else if k == "drm-pdev" {
            c.pdev = Some(v.to_ascii_lowercase());
        } else if let Some(engine) = k.strip_prefix("drm-engine-") {
            if engine.starts_with("capacity-") {
                continue;
            }
            let ns = v.split_whitespace().next().and_then(|n| n.parse().ok());
            if let Some(ns) = ns {
                c.engines.insert(engine.to_string(), ns);
            }
        } else if k.starts_with("drm-resident-vram") || k.starts_with("drm-resident-memory") {
            resident = Some(resident.unwrap_or(0) + parse_size(v).unwrap_or(0));
        } else if k.starts_with("drm-total-vram") {
            total = Some(total.unwrap_or(0) + parse_size(v).unwrap_or(0));
        } else if k == "drm-memory-vram" {
            memory = parse_size(v);
        }
    }
    let driver = driver?;
    let client_id = client_id?;
    c.mem = resident.or(total).or(memory);
    Some(((driver, client_id), c))
}

fn read_pid_clients(root: &SysRoot, pid: i32) -> Vec<(ClientKey, Client)> {
    let dir = root.proc.join(pid.to_string());
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    // fdinfo statt fd lesen: fdinfo ist für fremde Prozesse eher lesbar.
    for info in list_dir(dir.join("fdinfo")) {
        let Ok(text) = fs::read_to_string(&info) else {
            continue;
        };
        if !text.contains("drm-driver:") {
            continue;
        }
        if let Some((key, client)) = parse_fdinfo(&text) {
            if seen.insert(key.clone()) {
                out.push((key, client));
            }
        }
    }
    out
}

#[derive(Default)]
pub(crate) struct DrmTracker {
    /// Engine-Stände je (pid, client) vom vorherigen Tick.
    prev: HashMap<(i32, ClientKey), HashMap<String, u64>>,
    had_prev: bool,
}

impl DrmTracker {
    pub fn sample(
        &mut self,
        root: &SysRoot,
        pids: &[i32],
        elapsed_secs: f64,
    ) -> (HashMap<i32, ProcGpu>, HashMap<String, GpuTotals>) {
        let mut next = HashMap::new();
        let mut per_proc = HashMap::new();
        // Clients global deduplizieren, falls ein Client per fd-Weitergabe in
        // mehreren Prozessen auftaucht.
        let mut global: HashSet<ClientKey> = HashSet::new();
        let mut totals: HashMap<String, (f64, Option<u64>, bool)> = HashMap::new();
        let window_ns = elapsed_secs * 1e9;

        for &pid in pids {
            let clients = read_pid_clients(root, pid);
            if clients.is_empty() {
                continue;
            }
            let mut pct_sum = 0.0f64;
            let mut have_delta = false;
            let mut mem_sum = 0u64;
            let mut have_mem = false;
            for (key, c) in clients {
                let prev = self.prev.get(&(pid, key.clone()));
                let mut busy_ns = 0u64;
                if let Some(prev) = prev {
                    for (engine, ns) in &c.engines {
                        if let Some(p) = prev.get(engine) {
                            busy_ns = busy_ns.max(ns.saturating_sub(*p));
                        }
                    }
                    have_delta = true;
                }
                next.insert((pid, key.clone()), c.engines.clone());
                let pct = if window_ns > 0.0 {
                    busy_ns as f64 / window_ns * 100.0
                } else {
                    0.0
                };
                pct_sum += pct;
                if let Some(m) = c.mem {
                    mem_sum += m;
                    have_mem = true;
                }

                if global.insert(key) {
                    if let Some(pdev) = &c.pdev {
                        let e = totals.entry(pdev.clone()).or_insert((0.0, None, false));
                        e.0 += pct;
                        if prev.is_some() {
                            e.2 = true;
                        }
                        if let Some(m) = c.mem {
                            e.1 = Some(e.1.unwrap_or(0) + m);
                        }
                    }
                }
            }
            per_proc.insert(
                pid,
                ProcGpu {
                    gpu_pct: (have_delta && self.had_prev)
                        .then(|| pct_sum.clamp(0.0, 100.0) as f32),
                    gpu_mem_bytes: have_mem.then_some(mem_sum),
                },
            );
        }
        self.prev = next;
        self.had_prev = true;
        let totals = totals
            .into_iter()
            .map(|(pdev, (pct, mem, delta))| {
                (
                    pdev,
                    GpuTotals {
                        util_pct: delta.then(|| pct.clamp(0.0, 100.0) as f32),
                        vram_used_bytes: mem,
                    },
                )
            })
            .collect();
        (per_proc, totals)
    }
}
