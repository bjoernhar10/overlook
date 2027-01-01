//! Per-process GPU usage from DRM fdinfo (`/proc/<pid>/fdinfo/<fd>`).
//!
//! Drivers report engine usage in two ways:
//! - `drm-engine-<class>: <n> ns` (amdgpu, i915): busy time in nanoseconds.
//! - `drm-cycles-<class>` together with `drm-total-cycles-<class>` (xe): busy
//!   cycles and total cycles in the GPU clock domain.
//!
//! `drm-engine-capacity-<class>` is the number of identical engines in a class.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;

use super::procs::ProcGpu;
use super::SysRoot;
use crate::model::{EngineClass, EngineUtil};

/// Values of one GPU summed over all readable DRM clients.
#[derive(Debug, Clone, Default)]
pub(crate) struct GpuTotals {
    /// Busiest engine class, in percent. `None` if no client had usable data.
    pub util_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    /// Per engine class, percent.
    pub engines: BTreeMap<EngineClass, f64>,
    pub enc_pct: Option<f32>,
    pub dec_pct: Option<f32>,
}

/// Engine class name used by the driver -> our class.
pub(crate) fn engine_class(name: &str) -> EngineClass {
    match name {
        "rcs" | "render" | "gfx" => EngineClass::Render,
        "ccs" | "compute" => EngineClass::Compute,
        "bcs" | "copy" | "dma" | "sdma" | "blit" => EngineClass::Copy,
        "vcs" | "video" | "dec" | "decode" | "jpeg" | "vcn_dec" | "vcn_jpeg" | "uvd" => {
            EngineClass::Video
        }
        "vecs" | "video-enhance" | "enc" | "enc_1" | "enc_2" | "encode" | "vcn_enc" | "vce" => {
            EngineClass::VideoEnhance
        }
        other if other.starts_with("enc_") => EngineClass::VideoEnhance,
        other if other.starts_with("dec_") => EngineClass::Video,
        other => EngineClass::Other(other.to_string()),
    }
}

/// Stable order for output.
fn class_order(c: &EngineClass) -> (u8, String) {
    match c {
        EngineClass::Render => (0, String::new()),
        EngineClass::Compute => (1, String::new()),
        EngineClass::Copy => (2, String::new()),
        EngineClass::Video => (3, String::new()),
        EngineClass::VideoEnhance => (4, String::new()),
        EngineClass::Other(s) => (5, s.clone()),
    }
}

pub(crate) fn engine_list(map: &BTreeMap<EngineClass, f64>) -> Vec<EngineUtil> {
    let mut v: Vec<EngineUtil> = map
        .iter()
        .map(|(c, p)| EngineUtil {
            class: c.clone(),
            util_pct: p.clamp(0.0, 100.0) as f32,
        })
        .collect();
    v.sort_by_key(|e| class_order(&e.class));
    v
}

/// How an engine counter is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Busy nanoseconds.
    Nanos,
    /// Busy cycles, relative to `drm-total-cycles-*`.
    Cycles,
}

#[derive(Debug, Clone, Copy, Default)]
struct Engine {
    busy: u64,
    total: Option<u64>,
    capacity: u64,
    kind: Option<Kind>,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct Client {
    pdev: Option<String>,
    engines: BTreeMap<String, Engine>,
    mem: Option<u64>,
}

impl Client {
    /// True if the client reports at least one usable engine counter.
    fn has_engine_data(&self) -> bool {
        self.engines.values().any(|e| match e.kind {
            Some(Kind::Nanos) => true,
            Some(Kind::Cycles) => e.total.is_some(),
            None => false,
        })
    }
}

/// Deduplication key: driver, PCI address and client id. The client id is only
/// guaranteed to be unique per device, hence `drm-pdev` is part of the key.
pub(crate) type ClientKey = (String, String, String);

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

fn first_num(v: &str) -> Option<u64> {
    v.split_whitespace().next()?.parse().ok()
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
        let k = k.trim();
        let v = v.trim();
        if k == "drm-driver" {
            driver = Some(v.to_string());
        } else if k == "drm-client-id" {
            client_id = Some(v.to_string());
        } else if k == "drm-pdev" {
            c.pdev = Some(v.to_ascii_lowercase());
        } else if let Some(class) = k.strip_prefix("drm-engine-capacity-") {
            if let Some(n) = first_num(v) {
                c.engines.entry(class.to_string()).or_default().capacity = n.max(1);
            }
        } else if let Some(class) = k.strip_prefix("drm-engine-") {
            if let Some(ns) = first_num(v) {
                let e = c.engines.entry(class.to_string()).or_default();
                e.busy = ns;
                e.kind = Some(Kind::Nanos);
            }
        } else if let Some(class) = k.strip_prefix("drm-total-cycles-") {
            if let Some(n) = first_num(v) {
                c.engines.entry(class.to_string()).or_default().total = Some(n);
            }
        } else if let Some(class) = k.strip_prefix("drm-cycles-") {
            if let Some(n) = first_num(v) {
                let e = c.engines.entry(class.to_string()).or_default();
                e.busy = n;
                e.kind = Some(Kind::Cycles);
            }
        } else if k.starts_with("drm-resident-vram") || k.starts_with("drm-resident-memory") {
            resident = Some(resident.unwrap_or(0) + parse_size(v).unwrap_or(0));
        } else if k.starts_with("drm-total-vram") {
            total = Some(total.unwrap_or(0) + parse_size(v).unwrap_or(0));
        } else if k == "drm-memory-vram" {
            if let Some(sz) = parse_size(v) {
                memory = Some(memory.unwrap_or(0) + sz);
            }
        }
    }
    let driver = driver?;
    let client_id = client_id?;
    c.mem = resident.or(total).or(memory);
    let pdev = c.pdev.clone().unwrap_or_default();
    Some(((driver, pdev, client_id), c))
}

/// Result of reading one process.
pub(crate) struct PidClients {
    pub clients: Vec<(ClientKey, Client)>,
    /// False if the fd/fdinfo directory could not be listed (other user, gone).
    pub readable: bool,
}

fn parse_fdinfo_file(
    path: &std::path::Path,
    buf: &mut String,
    seen: &mut HashSet<ClientKey>,
    out: &mut Vec<(ClientKey, Client)>,
) {
    if !super::read_to_buf(path, buf) {
        return;
    }
    if !buf.contains("drm-driver:") {
        return;
    }
    if let Some((key, client)) = parse_fdinfo(buf) {
        if seen.insert(key.clone()) {
            out.push((key, client));
        }
    }
}

/// Reads all DRM clients of one process.
///
/// Fast path: when `/proc/<pid>/fd` exists, inspect symlink targets first and
/// only read `fdinfo/<fd>` for descriptors pointing under `/dev/dri/`. This
/// avoids opening thousands of non-DRM `fdinfo` files per tick.
/// Fallback: if `fd/` does not exist (e.g. minimal test fixtures), scan
/// `fdinfo/` directly once using the reusable buffer.
fn read_pid_clients(
    root: &SysRoot,
    pid: i32,
    buf: &mut String,
    path: &mut std::path::PathBuf,
) -> PidClients {
    path.clear();
    path.push(&root.proc);
    path.push(pid.to_string());
    path.push("fd");

    match fs::read_dir(&*path) {
        Ok(rd) => {
            let mut dri_fds: Vec<std::ffi::OsString> = Vec::new();
            for entry in rd.flatten() {
                let fname = entry.file_name();
                path.push(&fname);
                let is_dri = fs::read_link(&*path)
                    .map(|t| t.as_os_str().as_encoded_bytes().starts_with(b"/dev/dri/"))
                    .unwrap_or(false);
                path.pop();
                if is_dri {
                    dri_fds.push(fname);
                }
            }
            if dri_fds.is_empty() {
                return PidClients {
                    clients: Vec::new(),
                    readable: true,
                };
            }
            path.pop();
            path.push("fdinfo");
            let mut seen = HashSet::new();
            let mut out = Vec::new();
            for fd_name in dri_fds {
                path.push(&fd_name);
                parse_fdinfo_file(path, buf, &mut seen, &mut out);
                path.pop();
            }
            PidClients {
                clients: out,
                readable: true,
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            path.pop();
            path.push("fdinfo");
            match fs::read_dir(&*path) {
                Ok(rd) => {
                    let mut seen = HashSet::new();
                    let mut out = Vec::new();
                    for entry in rd.flatten() {
                        parse_fdinfo_file(&entry.path(), buf, &mut seen, &mut out);
                    }
                    PidClients {
                        clients: out,
                        readable: true,
                    }
                }
                Err(_) => PidClients {
                    clients: Vec::new(),
                    readable: false,
                },
            }
        }
        Err(_) => PidClients {
            clients: Vec::new(),
            readable: false,
        },
    }
}

/// Previous counters of one engine.
#[derive(Debug, Clone, Copy)]
struct PrevEngine {
    busy: u64,
    total: Option<u64>,
}

/// Computes utilisation per engine class (percent) between two samples of one
/// client. Returns `None` if there is no comparable engine.
fn class_deltas(
    cur: &Client,
    prev: &HashMap<String, PrevEngine>,
    window_ns: f64,
) -> Option<BTreeMap<EngineClass, f64>> {
    let mut out: BTreeMap<EngineClass, f64> = BTreeMap::new();
    let mut any = false;
    for (name, e) in &cur.engines {
        let Some(p) = prev.get(name) else { continue };
        let cap = e.capacity.max(1) as f64;
        let pct = match e.kind {
            Some(Kind::Nanos) => {
                if window_ns <= 0.0 {
                    continue;
                }
                // Non-monotonic updates: treat as no progress.
                let d = e.busy.saturating_sub(p.busy) as f64;
                d / (window_ns * cap) * 100.0
            }
            Some(Kind::Cycles) => {
                let (Some(t), Some(pt)) = (e.total, p.total) else {
                    continue;
                };
                let dt = t.saturating_sub(pt);
                if dt == 0 {
                    continue;
                }
                let d = e.busy.saturating_sub(p.busy) as f64;
                d / (dt as f64 * cap) * 100.0
            }
            None => continue,
        };
        any = true;
        let class = engine_class(name);
        let slot = out.entry(class).or_insert(0.0);
        // Same class reported twice (should not happen): keep the larger value.
        *slot = slot.max(pct.clamp(0.0, 100.0));
    }
    any.then_some(out)
}

fn snapshot_engines(c: &Client) -> HashMap<String, PrevEngine> {
    c.engines
        .iter()
        .map(|(k, e)| {
            (
                k.clone(),
                PrevEngine {
                    busy: e.busy,
                    total: e.total,
                },
            )
        })
        .collect()
}

/// Accumulator per GPU: class -> summed percent, memory, any delta seen.
#[derive(Default)]
struct TotalsAcc {
    classes: BTreeMap<EngineClass, f64>,
    mem: Option<u64>,
    delta: bool,
}

#[derive(Default)]
pub(crate) struct DrmTracker {
    /// Engine counters per (pid, client) from the previous tick.
    prev: HashMap<(i32, ClientKey), HashMap<String, PrevEngine>>,
    had_prev: bool,
    buf: String,
    path: std::path::PathBuf,
}

/// Per-process GPU result plus whether the process fdinfo was readable.
pub(crate) struct ProcGpuSample {
    pub gpu: HashMap<i32, ProcGpu>,
    pub totals: HashMap<String, GpuTotals>,
}

impl DrmTracker {
    pub fn sample(
        &mut self,
        root: &SysRoot,
        pids: &[i32],
        elapsed_secs: f64,
        privileged: &HashMap<i32, Vec<(ClientKey, Client)>>,
    ) -> ProcGpuSample {
        let mut next = HashMap::new();
        let mut per_proc = HashMap::new();
        // Deduplicate clients globally: a client can appear in several
        // processes through fd passing.
        let mut global: HashSet<ClientKey> = HashSet::new();
        // pdev -> (class -> summed percent, mem, any delta)
        let mut totals: HashMap<String, TotalsAcc> = HashMap::new();
        let window_ns = elapsed_secs * 1e9;

        for &pid in pids {
            let read = read_pid_clients(root, pid, &mut self.buf, &mut self.path);
            let clients = if read.readable {
                read.clients
            } else if let Some(p) = privileged.get(&pid) {
                p.clone()
            } else {
                continue;
            };
            if clients.is_empty() {
                continue;
            }
            // Sum per class over the clients of this process.
            let mut proc_classes: BTreeMap<EngineClass, f64> = BTreeMap::new();
            let mut have_delta = false;
            let mut usable = false;
            let mut mem_sum = 0u64;
            let mut have_mem = false;
            for (key, c) in clients {
                if c.has_engine_data() {
                    usable = true;
                }
                let prev = self.prev.get(&(pid, key.clone()));
                if let Some(prev) = prev {
                    if let Some(deltas) = class_deltas(&c, prev, window_ns) {
                        have_delta = true;
                        for (class, pct) in deltas {
                            *proc_classes.entry(class.clone()).or_insert(0.0) += pct;
                            if global.contains(&key) {
                                continue;
                            }
                            if let Some(pdev) = &c.pdev {
                                let e = totals.entry(pdev.clone()).or_default();
                                *e.classes.entry(class).or_insert(0.0) += pct;
                                e.delta = true;
                            }
                        }
                    }
                }
                next.insert((pid, key.clone()), snapshot_engines(&c));
                if let Some(m) = c.mem {
                    mem_sum += m;
                    have_mem = true;
                }
                if global.insert(key) {
                    if let Some(pdev) = &c.pdev {
                        let e = totals.entry(pdev.clone()).or_default();
                        if let Some(m) = c.mem {
                            e.mem = Some(e.mem.unwrap_or(0) + m);
                        }
                    }
                }
            }
            let gpu_pct = if have_delta && self.had_prev {
                proc_classes
                    .values()
                    .copied()
                    .fold(None, |acc: Option<f64>, v| {
                        Some(acc.map_or(v, |a| a.max(v)))
                    })
                    .map(|v| v.clamp(0.0, 100.0) as f32)
            } else {
                None
            };
            // A client without any usable engine key cannot give a utilisation.
            let gpu_pct = if usable { gpu_pct } else { None };
            per_proc.insert(
                pid,
                ProcGpu {
                    gpu_pct,
                    gpu_mem_bytes: have_mem.then_some(mem_sum),
                },
            );
        }
        self.prev = next;
        self.had_prev = true;
        let totals = totals
            .into_iter()
            .map(
                |(
                    pdev,
                    TotalsAcc {
                        classes,
                        mem,
                        delta,
                    },
                )| {
                    let util = if delta {
                        classes
                            .values()
                            .copied()
                            .fold(None, |acc: Option<f64>, v| {
                                Some(acc.map_or(v, |a| a.max(v)))
                            })
                            .map(|v| v.clamp(0.0, 100.0) as f32)
                    } else {
                        None
                    };
                    let get = |c: EngineClass| classes.get(&c).map(|v| v.clamp(0.0, 100.0) as f32);
                    (
                        pdev,
                        GpuTotals {
                            util_pct: util,
                            vram_used_bytes: mem,
                            enc_pct: if delta {
                                get(EngineClass::VideoEnhance)
                            } else {
                                None
                            },
                            dec_pct: if delta { get(EngineClass::Video) } else { None },
                            engines: classes,
                        },
                    )
                },
            )
            .collect();
        ProcGpuSample {
            gpu: per_proc,
            totals,
        }
    }
}

/// Parses the output of `tm-helper read-procs` (see the helper).
pub(crate) type HelperClients = HashMap<i32, Vec<(ClientKey, Client)>>;

pub(crate) fn parse_helper_output(text: &str) -> (HelperClients, HashMap<i32, u64>) {
    let mut clients: HashMap<i32, Vec<(ClientKey, Client)>> = HashMap::new();
    let mut io: HashMap<i32, u64> = HashMap::new();
    let mut pid: Option<i32> = None;
    let mut fd_lines: Vec<String> = Vec::new();
    let mut in_fd = false;
    let mut seen: HashMap<i32, HashSet<ClientKey>> = HashMap::new();
    let flush = |pid: Option<i32>,
                 lines: &mut Vec<String>,
                 clients: &mut HelperClients,
                 seen: &mut HashMap<i32, HashSet<ClientKey>>| {
        if let Some(pid) = pid {
            let text = lines.join("\n");
            if let Some((key, c)) = parse_fdinfo(&text) {
                if seen.entry(pid).or_default().insert(key.clone()) {
                    clients.entry(pid).or_default().push((key, c));
                }
            }
        }
        lines.clear();
    };
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("pid ") {
            if in_fd {
                flush(pid, &mut fd_lines, &mut clients, &mut seen);
                in_fd = false;
            }
            pid = rest.trim().parse().ok();
        } else if let Some(rest) = line.strip_prefix("io ") {
            if let (Some(pid), Ok(v)) = (pid, rest.trim().parse::<u64>()) {
                io.insert(pid, v);
            }
        } else if line == "fd" {
            if in_fd {
                flush(pid, &mut fd_lines, &mut clients, &mut seen);
            }
            in_fd = true;
        } else if line == "endfd" {
            if in_fd {
                flush(pid, &mut fd_lines, &mut clients, &mut seen);
                in_fd = false;
            }
        } else if in_fd && line.starts_with("drm-") {
            fd_lines.push(line.to_string());
        }
    }
    if in_fd {
        flush(pid, &mut fd_lines, &mut clients, &mut seen);
    }
    (clients, io)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XE: &str = "pos:\t0\nflags:\t0100002\ndrm-driver:\txe\ndrm-client-id:\t3\ndrm-pdev:\t0000:03:00.0\ndrm-total-vram0:\t23992 KiB\ndrm-resident-vram0:\t20000 KiB\ndrm-cycles-rcs:\t100\ndrm-total-cycles-rcs:\t1000\ndrm-cycles-bcs:\t0\ndrm-total-cycles-bcs:\t1000\ndrm-cycles-vcs:\t0\ndrm-total-cycles-vcs:\t1000\ndrm-engine-capacity-vcs:\t2\ndrm-cycles-vecs:\t0\ndrm-total-cycles-vecs:\t1000\ndrm-engine-capacity-vecs:\t2\ndrm-cycles-ccs:\t0\ndrm-total-cycles-ccs:\t1000\ndrm-engine-capacity-ccs:\t4\n";

    #[test]
    fn parses_xe_cycles() {
        let (key, c) = parse_fdinfo(XE).unwrap();
        assert_eq!(key, ("xe".into(), "0000:03:00.0".into(), "3".into()));
        assert_eq!(c.engines.len(), 5);
        assert_eq!(c.engines["ccs"].capacity, 4);
        assert_eq!(c.engines["rcs"].kind, Some(Kind::Cycles));
        assert!(c.has_engine_data());
        assert_eq!(c.mem, Some(20000 * 1024));
    }

    #[test]
    fn xe_compute_utilisation_divides_by_capacity() {
        let (_, a) = parse_fdinfo(XE).unwrap();
        // ccs: +400 busy cycles, +1000 total cycles, capacity 4 => 10 %.
        let next = XE.replace("drm-cycles-ccs:\t0", "drm-cycles-ccs:\t400");
        let next = next.replace(":\t1000\n", ":\t2000\n");
        let (_, b) = parse_fdinfo(&next).unwrap();
        let prev = snapshot_engines(&a);
        let d = class_deltas(&b, &prev, 1e9).unwrap();
        assert!((d[&EngineClass::Compute] - 10.0).abs() < 1e-6, "{d:?}");
        assert_eq!(d[&EngineClass::Render], 0.0);
    }

    #[test]
    fn no_engine_keys_means_no_data() {
        let t = "drm-driver:\txe\ndrm-client-id:\t1\ndrm-pdev:\t0000:03:00.0\n";
        let (_, c) = parse_fdinfo(t).unwrap();
        assert!(!c.has_engine_data());
    }

    #[test]
    fn engine_class_mapping() {
        assert_eq!(engine_class("ccs"), EngineClass::Compute);
        assert_eq!(engine_class("vecs"), EngineClass::VideoEnhance);
        assert_eq!(engine_class("gfx"), EngineClass::Render);
        assert_eq!(engine_class("foo"), EngineClass::Other("foo".into()));
    }

    #[test]
    fn client_dedup_key_includes_drm_pdev() {
        let a = "drm-driver:\txe\ndrm-client-id:\t5\ndrm-pdev:\t0000:00:02.0\ndrm-resident-vram0:\t1024 KiB\n";
        let b = "drm-driver:\txe\ndrm-client-id:\t5\ndrm-pdev:\t0000:03:00.0\ndrm-resident-vram0:\t2048 KiB\n";
        let (ka, _) = parse_fdinfo(a).unwrap();
        let (kb, _) = parse_fdinfo(b).unwrap();
        assert_ne!(
            ka, kb,
            "same drm-client-id on different drm-pdev must not collide"
        );
        let (ka2, _) = parse_fdinfo(a).unwrap();
        assert_eq!(
            ka, ka2,
            "identical (driver, pdev, client_id) must deduplicate"
        );
    }

    #[test]
    fn helper_output_is_parsed() {
        let text = "pid 42\nio 1234\nfd\ndrm-driver:\txe\ndrm-client-id:\t3\ndrm-pdev:\t0000:03:00.0\ndrm-cycles-ccs:\t5\ndrm-total-cycles-ccs:\t10\nendfd\npid 43\n";
        let (c, io) = parse_helper_output(text);
        assert_eq!(io[&42], 1234);
        assert_eq!(c[&42].len(), 1);
        assert!(!c.contains_key(&43));
    }
}
