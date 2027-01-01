//! Prozesse aus /proc/<pid>: CPU, Speicher, Swap, Laufwerks-I/O, Benutzer und app_id.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use super::{debug_log, file_name, list_dir, SysRoot};
use crate::model::ProcInfo;

/// Optionen der Prozesserfassung.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcOptions {
    /// Kernel-Threads (kthreadd und seine Nachkommen) anzeigen. Standard: false.
    pub include_kernel_threads: bool,
}

#[derive(Debug, Clone)]
struct Stat {
    name: String,
    ppid: i32,
    /// utime + stime in Ticks.
    cpu_ticks: u64,
    starttime: u64,
    flags: u64,
}

/// Zerlegt /proc/<pid>/stat. Der Prozessname in Klammern darf Leerzeichen und
/// Klammern enthalten, deshalb wird bis zur letzten ')' gelesen.
fn parse_stat(text: &str) -> Option<(i32, Stat)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let pid = text.get(..open)?.trim().parse().ok()?;
    let name = text.get(open + 1..close)?.to_string();
    let rest: Vec<&str> = text.get(close + 1..)?.split_whitespace().collect();
    // rest[0] = Feld 3 (state)
    let field = |n: usize| rest.get(n - 3).copied();
    let ppid = field(4)?.parse().ok()?;
    let utime: u64 = field(14)?.parse().ok()?;
    let stime: u64 = field(15)?.parse().ok()?;
    let starttime = field(22).and_then(|s| s.parse().ok()).unwrap_or(0);
    let flags = field(9).and_then(|s| s.parse().ok()).unwrap_or(0);
    Some((
        pid,
        Stat {
            name,
            ppid,
            cpu_ticks: utime + stime,
            starttime,
            flags,
        },
    ))
}

#[derive(Debug, Default)]
struct Status {
    uid: Option<u32>,
    vm_rss_kb: Option<u64>,
    rss_parts_kb: u64,
    vm_swap_kb: Option<u64>,
}

fn parse_status(text: &str) -> Status {
    let mut s = Status::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else {
            continue;
        };
        let num = || {
            v.split_whitespace()
                .next()
                .and_then(|n| n.parse::<u64>().ok())
        };
        match k {
            "Uid" => s.uid = num().map(|u| u as u32),
            "VmRSS" => s.vm_rss_kb = num(),
            "RssAnon" | "RssFile" | "RssShmem" => s.rss_parts_kb += num().unwrap_or(0),
            "VmSwap" => s.vm_swap_kb = num(),
            _ => {}
        }
    }
    s
}

/// Pss from /proc/<pid>/smaps_rollup in kB. None if not readable.
fn read_pss_kb(dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(dir.join("smaps_rollup")).ok()?;
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k == "Pss")
            .then(|| v.split_whitespace().next()?.parse::<u64>().ok())
            .flatten()
    })
}

/// read_bytes + write_bytes from /proc/<pid>/io. None if not readable (EACCES).
fn read_io(dir: &Path) -> Option<u64> {
    let text = fs::read_to_string(dir.join("io")).ok()?;
    let mut sum = 0;
    let mut found = false;
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k == "read_bytes" || k == "write_bytes" {
                sum += v.trim().parse::<u64>().unwrap_or(0);
                found = true;
            }
        }
    }
    found.then_some(sum)
}

fn read_cmdline(dir: &Path) -> String {
    fs::read(dir.join("cmdline"))
        .map(|b| {
            String::from_utf8_lossy(&b)
                .trim_end_matches('\0')
                .replace('\0', " ")
                .trim()
                .to_string()
        })
        .unwrap_or_default()
}

/// Gesamt-CPU-Zeit aller CPUs in Ticks (Summe der ersten 8 Felder der cpu-Zeile).
fn total_cpu_ticks(root: &SysRoot) -> Option<u64> {
    let text = fs::read_to_string(root.proc.join("stat")).ok()?;
    let line = text.lines().find(|l| l.starts_with("cpu "))?;
    Some(
        line.split_whitespace()
            .skip(1)
            .take(8)
            .filter_map(|v| v.parse::<u64>().ok())
            .sum(),
    )
}

fn read_passwd(root: &SysRoot) -> HashMap<u32, String> {
    let path = root
        .proc
        .parent()
        .map(|p| p.join("etc/passwd"))
        .unwrap_or_else(|| "/etc/passwd".into());
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(path) {
        for line in text.lines() {
            let f: Vec<&str> = line.split(':').collect();
            if f.len() >= 3 {
                if let Ok(uid) = f[2].parse::<u32>() {
                    map.entry(uid).or_insert_with(|| f[0].to_string());
                }
            }
        }
    }
    map
}

#[derive(Debug, Clone, Copy)]
struct Prev {
    starttime: u64,
    cpu_ticks: u64,
    io_bytes: Option<u64>,
}

/// GPU-Nutzung eines Prozesses.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ProcGpu {
    pub gpu_pct: Option<f32>,
    pub gpu_mem_bytes: Option<u64>,
}

pub(crate) struct ProcCollector {
    root: SysRoot,
    options: ProcOptions,
    prev: HashMap<i32, Prev>,
    prev_total: Option<u64>,
    prev_at: Option<std::time::Instant>,
    users: Option<HashMap<u32, String>>,
    gpu: super::drm::DrmTracker,
}

struct Raw {
    pid: i32,
    stat: Stat,
    cmdline: String,
    status: Status,
    io: Option<u64>,
    pss_kb: Option<u64>,
    cgroup: String,
}

impl ProcCollector {
    pub fn new(root: SysRoot) -> Self {
        Self {
            root,
            options: ProcOptions::default(),
            prev: HashMap::new(),
            prev_total: None,
            prev_at: None,
            users: None,
            gpu: super::drm::DrmTracker::default(),
        }
    }

    pub(crate) fn set_options(&mut self, options: ProcOptions) {
        self.options = options;
    }

    /// Liefert die Prozesse und die GPU-Summen je drm-pdev.
    pub fn sample(
        &mut self,
        now: std::time::Instant,
    ) -> (Vec<ProcInfo>, HashMap<String, super::drm::GpuTotals>) {
        let total = total_cpu_ticks(&self.root);
        let total_delta = match (total, self.prev_total) {
            (Some(t), Some(p)) => t.saturating_sub(p),
            _ => 0,
        };
        let elapsed = self
            .prev_at
            .map(|p| super::elapsed_secs(p, now))
            .unwrap_or(0.0);
        if self.users.is_none() {
            self.users = Some(read_passwd(&self.root));
        }

        let mut raws = Vec::new();
        for dir in list_dir(&self.root.proc) {
            let fname = file_name(&dir);
            if fname.is_empty() || !fname.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }
            // Prozess kann zwischen Auflisten und Lesen verschwinden.
            let Ok(stat_text) = fs::read_to_string(dir.join("stat")) else {
                continue;
            };
            let Some((pid, stat)) = parse_stat(&stat_text) else {
                continue;
            };
            let cmdline = read_cmdline(&dir);
            let status = fs::read_to_string(dir.join("status"))
                .map(|t| parse_status(&t))
                .unwrap_or_default();
            let io = read_io(&dir);
            let pss_kb = read_pss_kb(&dir);
            let cgroup = fs::read_to_string(dir.join("cgroup")).unwrap_or_default();
            raws.push(Raw {
                pid,
                stat,
                cmdline,
                status,
                io,
                pss_kb,
                cgroup,
            });
        }
        if raws.is_empty() {
            debug_log("procs: no processes found in proc");
        }

        // Kernel-Threads: PF_KTHREAD im flags-Feld von stat, kthreadd (PID 2)
        // und alle Nachkommen von kthreadd.
        const PF_KTHREAD: u64 = 0x0020_0000;
        let parents: HashMap<i32, i32> = raws.iter().map(|r| (r.pid, r.stat.ppid)).collect();
        let descends_from_kthreadd = |pid: i32| -> bool {
            let mut cur = pid;
            for _ in 0..64 {
                if cur == 2 {
                    return true;
                }
                match parents.get(&cur) {
                    Some(&p) if p > 0 && p != cur => cur = p,
                    _ => return false,
                }
            }
            false
        };
        let kernel: HashSet<i32> = raws
            .iter()
            .filter(|r| r.stat.flags & PF_KTHREAD != 0 || descends_from_kthreadd(r.pid))
            .map(|r| r.pid)
            .collect();

        // app_id je PID aus der cgroup, danach Vererbung.
        let mut app_ids: HashMap<i32, Option<String>> = raws
            .iter()
            .map(|r| (r.pid, app_id_from_cgroup(&r.cgroup)))
            .collect();
        let by_pid: HashMap<i32, &Raw> = raws.iter().map(|r| (r.pid, r)).collect();
        let own: HashMap<i32, Option<String>> = app_ids.clone();
        for r in &raws {
            if app_ids.get(&r.pid).is_some_and(|a| a.is_some()) {
                continue;
            }
            let mut cur = r.stat.ppid;
            let mut seen = HashSet::new();
            for _ in 0..64 {
                if cur <= 1 || !seen.insert(cur) {
                    break;
                }
                let Some(parent) = by_pid.get(&cur) else {
                    break;
                };
                if is_session_boundary(parent) || kernel.contains(&cur) {
                    break;
                }
                if let Some(Some(app)) = own.get(&cur) {
                    app_ids.insert(r.pid, Some(app.clone()));
                    break;
                }
                cur = parent.stat.ppid;
            }
        }

        let pids: Vec<i32> = raws.iter().map(|r| r.pid).collect();
        let privileged = super::privread::snapshot();
        let drm = self
            .gpu
            .sample(&self.root, &pids, elapsed, &privileged.clients);
        let proc_gpu = drm.gpu;
        let gpu_totals = drm.totals;

        let mut next_prev = HashMap::new();
        let mut out = Vec::new();
        for r in &raws {
            let prev = self
                .prev
                .get(&r.pid)
                .filter(|p| p.starttime == r.stat.starttime);
            next_prev.insert(
                r.pid,
                Prev {
                    starttime: r.stat.starttime,
                    cpu_ticks: r.stat.cpu_ticks,
                    io_bytes: r.io.or_else(|| privileged.io.get(&r.pid).copied()),
                },
            );
            if !self.options.include_kernel_threads && kernel.contains(&r.pid) {
                continue;
            }
            // Share of the whole CPU: 100 % = all logical threads busy.
            let cpu_pct = match prev {
                Some(p) if total_delta > 0 => {
                    let d = r.stat.cpu_ticks.saturating_sub(p.cpu_ticks);
                    Some(((d as f64 / total_delta as f64) * 100.0).clamp(0.0, 100.0) as f32)
                }
                _ => None,
            };
            // io of other users is only readable through the privileged helper.
            let io_now = r.io.or_else(|| privileged.io.get(&r.pid).copied());
            let disk_bps = match (prev, io_now) {
                (Some(p), Some(io)) if elapsed > 0.0 => p
                    .io_bytes
                    .map(|b| (io.saturating_sub(b) as f64 / elapsed).round() as u64),
                _ => None,
            };
            // Prefer PSS (shared pages split between sharers), fall back to RSS.
            let mem_kb = r
                .pss_kb
                .or(r.status.vm_rss_kb)
                .unwrap_or(r.status.rss_parts_kb);
            let user = r.status.uid.map(|uid| {
                self.users
                    .as_ref()
                    .and_then(|u| u.get(&uid).cloned())
                    .unwrap_or_else(|| uid.to_string())
            });
            let gpu = proc_gpu.get(&r.pid).copied().unwrap_or_default();
            out.push(ProcInfo {
                pid: r.pid,
                ppid: r.stat.ppid,
                name: r.stat.name.clone(),
                cmdline: r.cmdline.clone(),
                user,
                app_id: app_ids.get(&r.pid).cloned().flatten(),
                cpu_pct,
                mem_bytes: mem_kb * 1024,
                swap_bytes: r.status.vm_swap_kb.unwrap_or(0) * 1024,
                disk_bps,
                gpu_pct: gpu.gpu_pct,
                gpu_mem_bytes: gpu.gpu_mem_bytes,
            });
        }
        out.sort_by_key(|p| p.pid);
        self.prev = next_prev;
        self.prev_total = total;
        self.prev_at = Some(now);
        (out, gpu_totals)
    }
}

fn is_session_boundary(r: &Raw) -> bool {
    r.pid == 1
        || r.pid == 2
        || (r.stat.name == "systemd" && r.cmdline.split_whitespace().any(|a| a == "--user"))
}

/// Dekodiert systemd-Escapes wie \x2d.
pub(crate) fn unescape_unit(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() && bytes[i + 1] == b'x' {
            if let Some(v) = std::str::from_utf8(&bytes[i + 2..i + 4])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
            {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Ermittelt die app_id aus dem Inhalt von /proc/<pid>/cgroup (cgroup v2).
///
/// - app-<launcher>-<APPID>-<random>.scope -> APPID
/// - app-flatpak-<APPID>-<n>.scope -> APPID
/// - snap.<name>.<app>.<...>.scope/.service -> snap.<name>.<app>
pub fn app_id_from_cgroup(cgroup: &str) -> Option<String> {
    for line in cgroup.lines() {
        // v2: "0::/path"; v1: "N:controller:/path" - Pfad ist jeweils der Rest nach dem zweiten ':'.
        let path = line.splitn(3, ':').nth(2).unwrap_or(line);
        for comp in path.split('/') {
            if let Some(id) = app_id_from_unit(comp) {
                return Some(id);
            }
        }
    }
    None
}

fn app_id_from_unit(unit: &str) -> Option<String> {
    let unit = unescape_unit(unit);
    if let Some(rest) = unit.strip_prefix("snap.") {
        let mut parts = rest.split('.');
        let snap = parts.next().filter(|s| !s.is_empty())?;
        let app = parts
            .next()
            .filter(|s| !s.is_empty() && !matches!(*s, "service" | "scope"))
            .unwrap_or(snap);
        let app = app
            .strip_suffix(".service")
            .or_else(|| app.strip_suffix(".scope"))
            .unwrap_or(app);
        return Some(format!("snap.{snap}.{app}"));
    }
    let rest = unit.strip_prefix("app-")?;
    let rest = rest
        .strip_suffix(".scope")
        .or_else(|| rest.strip_suffix(".service"))?;
    // Letztes Segment ist die Zufallskennung.
    let (head, _random) = rest.rsplit_once('-')?;
    if let Some(flatpak) = head.strip_prefix("flatpak-") {
        return (!flatpak.is_empty()).then(|| flatpak.to_string());
    }
    // head = <launcher>-<APPID>; Launcher kann selbst '-' enthalten? Üblich sind
    // gnome, KDE, plasma, flatpak. APPID beginnt nach dem ersten '-'.
    let (_launcher, app) = head.split_once('-')?;
    (!app.is_empty()).then(|| app.to_string())
}
