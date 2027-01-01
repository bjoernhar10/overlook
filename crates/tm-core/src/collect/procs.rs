//! Processes from `/proc/<pid>`: CPU, memory, swap, disk I/O, user, and app_id.
//!
//! Designed for low per-tick self-overhead:
//! - Reuses a single `String` and `PathBuf` across all `/proc/<pid>/*` reads.
//! - Caches static per-process metadata (`cmdline`, `own_app_id`,
//!   `is_session_boundary`) keyed by `(pid, starttime)`.
//! - Caches UID -> username lookups (including fallback numeric strings).
//! - Skips reading `status`, `io`, `smaps_rollup`, `cmdline`, `cgroup`, and
//!   DRM fdinfo for kernel threads when `include_kernel_threads` is `false`.
//! - Full process details (open files, sockets, exe/cwd) are loaded on demand
//!   via `proc_details`, never during periodic sampling.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::{debug_log, read_to_buf, SysRoot};
use crate::model::ProcInfo;

/// Process collection options.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ProcOptions {
    /// Show kernel threads (`kthreadd` and its descendants). Default: `false`.
    pub include_kernel_threads: bool,
}

#[derive(Debug, Clone)]
struct Stat {
    name: String,
    ppid: i32,
    /// utime + stime in clock ticks.
    cpu_ticks: u64,
    starttime: u64,
    flags: u64,
}

/// Parses `/proc/<pid>/stat` without intermediate `Vec` allocations.
/// The process name in parentheses may contain spaces and parentheses, so we
/// split on the first `(` and last `)`.
fn parse_stat(text: &str) -> Option<(i32, Stat)> {
    let open = text.find('(')?;
    let close = text.rfind(')')?;
    let pid = text.get(..open)?.trim().parse().ok()?;
    let name = text.get(open + 1..close)?.to_string();
    let mut it = text.get(close + 1..)?.split_whitespace();
    // field 3 = state (index 0)
    let _state = it.next()?;
    // field 4 = ppid (index 1)
    let ppid = it.next()?.parse().ok()?;
    // skip fields 5..=8 (4 items) -> land on field 9 = flags
    let flags = it.nth(4).and_then(|s| s.parse().ok()).unwrap_or(0);
    // skip fields 10..=13 (4 items) -> land on field 14 = utime
    let utime: u64 = it.nth(4)?.parse().ok()?;
    // field 15 = stime
    let stime: u64 = it.next()?.parse().ok()?;
    // skip fields 16..=21 (6 items) -> land on field 22 = starttime
    let starttime = it.nth(6).and_then(|s| s.parse().ok()).unwrap_or(0);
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

/// Pss from `/proc/<pid>/smaps_rollup` in kB. `None` if not readable.
fn read_pss_kb(path: &Path, buf: &mut String) -> Option<u64> {
    if !read_to_buf(path, buf) {
        return None;
    }
    buf.lines().find_map(|l| {
        let (k, v) = l.split_once(':')?;
        (k == "Pss")
            .then(|| v.split_whitespace().next()?.parse::<u64>().ok())
            .flatten()
    })
}

/// `read_bytes + write_bytes` from `/proc/<pid>/io`. `None` if not readable (EACCES).
fn read_io(path: &Path, buf: &mut String) -> Option<u64> {
    if !read_to_buf(path, buf) {
        return None;
    }
    let mut sum = 0;
    let mut found = false;
    for line in buf.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k == "read_bytes" || k == "write_bytes" {
                sum += v.trim().parse::<u64>().unwrap_or(0);
                found = true;
            }
        }
    }
    found.then_some(sum)
}

fn read_cmdline(path: &Path, bytes_buf: &mut Vec<u8>) -> String {
    use std::io::Read;
    bytes_buf.clear();
    let Ok(mut f) = fs::File::open(path) else {
        return String::new();
    };
    if f.read_to_end(bytes_buf).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(bytes_buf)
        .trim_end_matches('\0')
        .replace('\0', " ")
        .trim()
        .to_string()
}

/// Total CPU time across all CPUs in clock ticks (sum of first 8 fields of `cpu `).
fn total_cpu_ticks(root: &SysRoot, buf: &mut String, path: &mut PathBuf) -> Option<u64> {
    path.clear();
    path.push(&root.proc);
    path.push("stat");
    if !read_to_buf(&*path, buf) {
        return None;
    }
    let line = buf.lines().find(|l| l.starts_with("cpu "))?;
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
            let mut it = line.split(':');
            let Some(name) = it.next() else { continue };
            let _pw = it.next();
            if let Some(uid) = it.next().and_then(|s| s.parse::<u32>().ok()) {
                map.entry(uid).or_insert_with(|| name.to_string());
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

/// Static per-process metadata cached across ticks while `(pid, starttime)` matches.
#[derive(Debug, Clone)]
struct CachedMeta {
    starttime: u64,
    cmdline: String,
    own_app_id: Option<String>,
    session_boundary: bool,
    pss_kb: Option<u64>,
    pss_rss_kb: Option<u64>,
    pss_tick: u64,
}

/// GPU usage of a single process.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct ProcGpu {
    pub gpu_pct: Option<f32>,
    pub gpu_mem_bytes: Option<u64>,
}

pub(crate) struct ProcCollector {
    root: SysRoot,
    options: ProcOptions,
    prev: HashMap<i32, Prev>,
    meta_cache: HashMap<i32, CachedMeta>,
    prev_total: Option<u64>,
    prev_at: Option<std::time::Instant>,
    users: Option<HashMap<u32, String>>,
    gpu: super::drm::DrmTracker,
    tick: u64,
    buf: String,
    bytes_buf: Vec<u8>,
    path: PathBuf,
}

struct Raw {
    pid: i32,
    stat: Stat,
    cmdline: String,
    status: Status,
    io: Option<u64>,
    pss_kb: Option<u64>,
    own_app_id: Option<String>,
    session_boundary: bool,
}

impl ProcCollector {
    pub fn new(root: SysRoot) -> Self {
        Self {
            root,
            options: ProcOptions::default(),
            prev: HashMap::new(),
            meta_cache: HashMap::new(),
            prev_total: None,
            prev_at: None,
            users: None,
            gpu: super::drm::DrmTracker::default(),
            tick: 0,
            buf: String::with_capacity(4096),
            bytes_buf: Vec::with_capacity(1024),
            path: PathBuf::with_capacity(128),
        }
    }

    pub(crate) fn set_options(&mut self, options: ProcOptions) {
        self.options = options;
    }

    /// Returns the process list and per-GPU DRM totals keyed by `drm-pdev`.
    pub fn sample(
        &mut self,
        now: std::time::Instant,
        scan_drm: bool,
    ) -> (Vec<ProcInfo>, HashMap<String, super::drm::GpuTotals>) {
        const PF_KTHREAD: u64 = 0x0020_0000;
        const PSS_REFRESH_TICKS: u64 = 5;
        let tick = self.tick;
        self.tick = self.tick.wrapping_add(1);

        let total = total_cpu_ticks(&self.root, &mut self.buf, &mut self.path);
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

        let mut raws = Vec::with_capacity(self.prev.len().max(64));
        let mut parents: HashMap<i32, i32> = HashMap::with_capacity(self.prev.len().max(64));
        let mut next_meta: HashMap<i32, CachedMeta> =
            HashMap::with_capacity(self.meta_cache.len().max(64));

        if let Ok(rd) = fs::read_dir(&self.root.proc) {
            for entry in rd.flatten() {
                let fname = entry.file_name();
                let Some(fname_str) = fname.to_str() else {
                    continue;
                };
                if fname_str.is_empty() || !fname_str.bytes().all(|b| b.is_ascii_digit()) {
                    continue;
                }

                self.path.clear();
                self.path.push(&self.root.proc);
                self.path.push(fname_str);

                self.path.push("stat");
                if !read_to_buf(&self.path, &mut self.buf) {
                    continue;
                }
                self.path.pop();

                let Some((pid, stat)) = parse_stat(&self.buf) else {
                    continue;
                };
                parents.insert(pid, stat.ppid);

                // Fast skip for kernel threads when not requested: avoid 5+ extra syscalls each.
                if !self.options.include_kernel_threads && (stat.flags & PF_KTHREAD != 0) {
                    continue;
                }

                self.path.push("status");
                let status = if read_to_buf(&self.path, &mut self.buf) {
                    parse_status(&self.buf)
                } else {
                    Status::default()
                };
                self.path.pop();

                self.path.push("io");
                let io = read_io(&self.path, &mut self.buf);
                self.path.pop();

                let cur_rss = status.vm_rss_kb;
                let (cmdline, own_app_id, session_boundary, pss_kb) = if let Some(cached) = self
                    .meta_cache
                    .get(&pid)
                    .filter(|c| c.starttime == stat.starttime)
                {
                    let rss_changed = match (cur_rss, cached.pss_rss_kb) {
                        (Some(now_r), Some(prev_r)) => {
                            let diff = now_r.abs_diff(prev_r);
                            diff > 1024 || diff * 50 > prev_r.max(1)
                        }
                        _ => false,
                    };
                    let staggered_due = tick.saturating_sub(cached.pss_tick) >= PSS_REFRESH_TICKS
                        && (tick + pid as u64).is_multiple_of(PSS_REFRESH_TICKS);
                    let (pss_kb, pss_rss_kb, pss_tick) = if rss_changed || staggered_due {
                        self.path.push("smaps_rollup");
                        let p = read_pss_kb(&self.path, &mut self.buf);
                        self.path.pop();
                        (p, cur_rss, tick)
                    } else {
                        (cached.pss_kb, cached.pss_rss_kb, cached.pss_tick)
                    };
                    next_meta.insert(
                        pid,
                        CachedMeta {
                            starttime: cached.starttime,
                            cmdline: cached.cmdline.clone(),
                            own_app_id: cached.own_app_id.clone(),
                            session_boundary: cached.session_boundary,
                            pss_kb,
                            pss_rss_kb,
                            pss_tick,
                        },
                    );
                    (
                        cached.cmdline.clone(),
                        cached.own_app_id.clone(),
                        cached.session_boundary,
                        pss_kb,
                    )
                } else {
                    self.path.push("cmdline");
                    let cmdline = read_cmdline(&self.path, &mut self.bytes_buf);
                    self.path.pop();

                    self.path.push("cgroup");
                    let own_app_id = if read_to_buf(&self.path, &mut self.buf) {
                        app_id_from_cgroup(&self.buf)
                    } else {
                        None
                    };
                    self.path.pop();

                    self.path.push("smaps_rollup");
                    let pss_kb = read_pss_kb(&self.path, &mut self.buf);
                    self.path.pop();

                    let session_boundary = pid == 1
                        || pid == 2
                        || (stat.name == "systemd"
                            && cmdline.split_whitespace().any(|a| a == "--user"));

                    next_meta.insert(
                        pid,
                        CachedMeta {
                            starttime: stat.starttime,
                            cmdline: cmdline.clone(),
                            own_app_id: own_app_id.clone(),
                            session_boundary,
                            pss_kb,
                            pss_rss_kb: cur_rss,
                            pss_tick: tick,
                        },
                    );
                    (cmdline, own_app_id, session_boundary, pss_kb)
                };

                raws.push(Raw {
                    pid,
                    stat,
                    cmdline,
                    status,
                    io,
                    pss_kb,
                    own_app_id,
                    session_boundary,
                });
            }
        }
        self.meta_cache = next_meta;

        if raws.is_empty() && parents.is_empty() {
            debug_log("procs: no processes found in proc");
        }

        // Kernel threads: PF_KTHREAD in stat flags, kthreadd (PID 2), and descendants of PID 2.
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

        // Inherit app_id from parent process up to session boundaries.
        let by_pid: HashMap<i32, usize> =
            raws.iter().enumerate().map(|(i, r)| (r.pid, i)).collect();
        let mut resolved_apps: Vec<Option<String>> =
            raws.iter().map(|r| r.own_app_id.clone()).collect();
        let mut seen = HashSet::with_capacity(8);
        for (idx, r) in raws.iter().enumerate() {
            if resolved_apps[idx].is_some() {
                continue;
            }
            let mut cur = r.stat.ppid;
            seen.clear();
            for _ in 0..64 {
                if cur <= 1 || !seen.insert(cur) {
                    break;
                }
                let Some(&pidx) = by_pid.get(&cur) else {
                    break;
                };
                let parent = &raws[pidx];
                if parent.session_boundary || kernel.contains(&cur) {
                    break;
                }
                if let Some(app) = &parent.own_app_id {
                    resolved_apps[idx] = Some(app.clone());
                    break;
                }
                cur = parent.stat.ppid;
            }
        }

        let privileged = super::privread::snapshot();
        let (proc_gpu, gpu_totals) = if scan_drm {
            // Only scan DRM fdinfo for non-kernel processes.
            let drm_pids: Vec<i32> = raws
                .iter()
                .filter(|r| !kernel.contains(&r.pid))
                .map(|r| r.pid)
                .collect();
            let drm = self
                .gpu
                .sample(&self.root, &drm_pids, elapsed, &privileged.clients);
            (drm.gpu, drm.totals)
        } else {
            (HashMap::new(), HashMap::new())
        };

        let users = self.users.as_mut().expect("users initialised above");
        let mut next_prev = HashMap::with_capacity(raws.len());
        let mut out = Vec::with_capacity(raws.len());
        for (idx, r) in raws.into_iter().enumerate() {
            let prev = self
                .prev
                .get(&r.pid)
                .filter(|p| p.starttime == r.stat.starttime);
            let io_now = r.io.or_else(|| privileged.io.get(&r.pid).copied());
            next_prev.insert(
                r.pid,
                Prev {
                    starttime: r.stat.starttime,
                    cpu_ticks: r.stat.cpu_ticks,
                    io_bytes: io_now,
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
            let user = r
                .status
                .uid
                .map(|uid| users.entry(uid).or_insert_with(|| uid.to_string()).clone());
            let gpu = proc_gpu.get(&r.pid).copied().unwrap_or_default();
            out.push(ProcInfo {
                pid: r.pid,
                ppid: r.stat.ppid,
                name: r.stat.name,
                cmdline: r.cmdline,
                user,
                app_id: resolved_apps[idx].take(),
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

/// Decodes systemd unit escapes like `\x2d`.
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

/// Extracts an `app_id` from `/proc/<pid>/cgroup` (cgroup v2).
///
/// - `app-<launcher>-<APPID>-<random>.scope` -> `APPID`
/// - `app-flatpak-<APPID>-<n>.scope` -> `APPID`
/// - `snap.<name>.<app>.<...>.scope/.service` -> `snap.<name>.<app>`
pub fn app_id_from_cgroup(cgroup: &str) -> Option<String> {
    for line in cgroup.lines() {
        let path = line.splitn(3, ':').nth(2).unwrap_or(line);
        for comp in path.split('/') {
            if let Some(id) = app_id_from_unit(comp) {
                return Some(id);
            }
        }
    }
    None
}

const KNOWN_LAUNCHERS: &[&str] = &[
    "gnome", "kde", "plasma", "xdg", "cinnamon", "xfce", "mate", "hyprland", "sway",
];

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

    // Systemd template instances: app-<name>@<instance>.service or app-<launcher>-<id>@<id>.service
    let head = if let Some((before_at, _inst)) = rest.split_once('@') {
        before_at
    } else if let Some((before_rand, _rand)) = rest.rsplit_once('-') {
        before_rand
    } else {
        rest
    };

    if let Some(flatpak) = head.strip_prefix("flatpak-") {
        return (!flatpak.is_empty()).then(|| flatpak.to_string());
    }
    if let Some((prefix, app)) = head.split_once('-') {
        if KNOWN_LAUNCHERS
            .iter()
            .any(|l| l.eq_ignore_ascii_case(prefix))
            && !app.is_empty()
        {
            return Some(app.to_string());
        }
    }
    (!head.is_empty()).then(|| head.to_string())
}

#[cfg(test)]
mod cgroup_tests {
    use super::*;

    #[test]
    fn extracts_flatpak_snap_kde_gnome_and_template_app_ids() {
        assert_eq!(
            app_id_from_cgroup(
                "0::/user.slice/app.slice/app-flatpak-org.mozilla.firefox-12345.scope"
            ),
            Some("org.mozilla.firefox".into())
        );
        assert_eq!(
            app_id_from_cgroup(
                "0::/user.slice/app.slice/app-flatpak-com.visualstudio.code@123.service"
            ),
            Some("com.visualstudio.code".into())
        );
        assert_eq!(
            app_id_from_cgroup("0::/user.slice/snap.firefox.firefox.6f2a1b3c-1234.scope"),
            Some("snap.firefox.firefox".into())
        );
        assert_eq!(
            app_id_from_cgroup("0::/user.slice/app.slice/app-gnome-org.gnome.Terminal-999.scope"),
            Some("org.gnome.Terminal".into())
        );
        assert_eq!(
            app_id_from_cgroup("0::/user.slice/app.slice/app-kde-org.kde.konsole-42.scope"),
            Some("org.kde.konsole".into())
        );
        assert_eq!(
            app_id_from_cgroup("0::/user.slice/app.slice/app-firefox@autostart.service"),
            Some("firefox".into())
        );
        assert_eq!(
            app_id_from_cgroup("0::/user.slice/app.slice/app-org.kde.dolphin@1234.service"),
            Some("org.kde.dolphin".into())
        );
        assert_eq!(
            app_id_from_cgroup("0::/user.slice/app.slice/app-org.mozilla.firefox-8888.scope"),
            Some("org.mozilla.firefox".into())
        );
    }
}
