//! Adapter between UI and backend process/service/sampler actions.
//!
//! All blocking calls run on `gio::spawn_blocking`. Thin adapter functions
//! isolate upcoming backend v0.2 APIs (`procs::details`, `procs::set_nice`,
//! `Sampler::set_interval`) so swapping to them is a single-site change.

use std::path::Path;
use std::sync::mpsc::Receiver;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gtk::gio;
pub use tm_core::KillSignal;
use tm_core::{procs, services, ActionError, ProcInfo, Sampler, ServiceScope, Snapshot};

/// Single entry point for privileged process signals.
pub fn privileged(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
    procs::signal_privileged(pid, signal)
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ActionError> {
    gio::spawn_blocking(f)
        .await
        .map_err(|_| ActionError::Other("Action was canceled".into()))
}

/// Thin adapter for spawning the sampler at a configured interval.
pub fn spawn_sampler(interval: Duration) -> Receiver<Snapshot> {
    if use_mock_sampler() {
        Sampler::spawn_mock(interval)
    } else {
        Sampler::spawn(interval)
    }
}

pub async fn terminate(pid: i32) -> Result<(), ActionError> {
    blocking(move || procs::terminate(pid)).await?
}

pub async fn kill(pid: i32) -> Result<(), ActionError> {
    blocking(move || procs::kill(pid)).await?
}

pub async fn privileged_async(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
    blocking(move || privileged(pid, signal)).await?
}

/// Isolated stub for process priority changes (hidden from UI until tm-core
/// exposes `procs::set_nice`).
#[allow(dead_code)]
pub async fn set_priority_stub(_pid: i32, _nice: i32) -> Result<(), ActionError> {
    Err(ActionError::Unsupported)
}

pub async fn enable_privileged_reads() -> Result<(), ActionError> {
    blocking(procs::enable_privileged_reads).await?
}

pub fn disable_privileged_reads() {
    procs::disable_privileged_reads();
}

pub fn privileged_reads_enabled() -> bool {
    procs::privileged_reads_enabled()
}

/// Process details shown in the Process Detail dialog.
/// Populated from `ProcInfo` plus a best-effort `/proc/<pid>` read until
/// `tm_core::procs::details(pid)` is available.
#[derive(Clone, Debug)]
pub struct ProcessDetails {
    pub name: String,
    pub pid: i32,
    pub ppid: i32,
    pub user: Option<String>,
    pub cmdline: Option<String>,
    pub exe: Option<String>,
    pub cwd: Option<String>,
    pub state: Option<String>,
    pub threads: Option<u32>,
    pub cpu_pct: Option<f32>,
    pub mem_bytes: u64,
    pub pss_bytes: Option<u64>,
    pub rss_bytes: Option<u64>,
    pub swap_bytes: u64,
    pub disk_bps: Option<u64>,
    pub gpu_pct: Option<f32>,
    pub gpu_mem_bytes: Option<u64>,
    pub start_time: Option<String>,
}

pub fn process_details(p: &ProcInfo) -> ProcessDetails {
    let proc_dir = format!("/proc/{}", p.pid);
    let exe = std::fs::read_link(format!("{proc_dir}/exe"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned());
    let cwd = std::fs::read_link(format!("{proc_dir}/cwd"))
        .ok()
        .map(|path| path.to_string_lossy().into_owned());

    let mut state = None;
    let mut threads = None;
    let mut rss_bytes = None;
    if let Ok(status) = std::fs::read_to_string(format!("{proc_dir}/status")) {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("State:") {
                state = Some(rest.trim().to_owned());
            } else if let Some(rest) = line.strip_prefix("Threads:") {
                threads = rest.trim().parse::<u32>().ok();
            } else if let Some(rest) = line.strip_prefix("VmRSS:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    rss_bytes = Some(kb.saturating_mul(1024));
                }
            }
        }
    }

    let mut pss_bytes = None;
    if let Ok(smaps) = std::fs::read_to_string(format!("{proc_dir}/smaps_rollup")) {
        for line in smaps.lines() {
            if let Some(rest) = line.strip_prefix("Pss:") {
                if let Some(kb) = rest
                    .split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    pss_bytes = Some(kb.saturating_mul(1024));
                }
                break;
            }
        }
    }

    let start_time = read_start_time(p.pid);

    ProcessDetails {
        name: p.name.clone(),
        pid: p.pid,
        ppid: p.ppid,
        user: p.user.clone(),
        cmdline: (!p.cmdline.trim().is_empty()).then(|| p.cmdline.clone()),
        exe,
        cwd,
        state,
        threads,
        cpu_pct: p.cpu_pct,
        mem_bytes: p.mem_bytes,
        pss_bytes,
        rss_bytes,
        swap_bytes: p.swap_bytes,
        disk_bps: p.disk_bps,
        gpu_pct: p.gpu_pct,
        gpu_mem_bytes: p.gpu_mem_bytes,
        start_time,
    }
}

fn read_start_time(pid: i32) -> Option<String> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let after_comm = stat.rsplit_once(')')?.1;
    let fields: Vec<&str> = after_comm.split_whitespace().collect();
    // Field 22 in /proc/<pid>/stat is starttime (index 19 after ')').
    let ticks = fields.get(19)?.parse::<u64>().ok()?;
    let btime = std::fs::read_to_string("/proc/stat")
        .ok()?
        .lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse::<u64>().ok())?;
    let hz: u64 = 100;
    let started_secs = btime.saturating_add(ticks / hz);
    let now_secs = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
    let elapsed = now_secs.saturating_sub(started_secs);
    let h = elapsed / 3600;
    let m = (elapsed % 3600) / 60;
    let s = elapsed % 60;
    Some(if h > 0 {
        format!("{h}h {m:02}m ago")
    } else if m > 0 {
        format!("{m}m {s:02}s ago")
    } else {
        format!("{s}s ago")
    })
}

/// Opens the parent directory of a process executable in the default file manager.
pub fn open_file_location(pid: i32, exe: Option<&str>) -> Result<(), String> {
    let resolved = match exe {
        Some(path) if !path.is_empty() => Path::new(path).to_path_buf(),
        _ => std::fs::read_link(format!("/proc/{pid}/exe"))
            .map_err(|_| "Executable path is not readable".to_owned())?,
    };
    let dir = resolved
        .parent()
        .filter(|p| p.exists())
        .ok_or_else(|| "Folder no longer exists".to_owned())?;
    let uri = format!("file://{}", dir.to_string_lossy());
    if gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE).is_ok() {
        return Ok(());
    }
    std::process::Command::new("xdg-open")
        .arg(dir)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Could not open folder: {e}"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
    Enable,
    Disable,
}

pub async fn service(
    action: ServiceAction,
    scope: ServiceScope,
    name: String,
) -> Result<(), ActionError> {
    blocking(move || match action {
        ServiceAction::Start => services::start(scope, &name),
        ServiceAction::Stop => services::stop(scope, &name),
        ServiceAction::Restart => services::restart(scope, &name),
        ServiceAction::Enable => services::enable(scope, &name),
        ServiceAction::Disable => services::disable(scope, &name),
    })
    .await?
}

/// Display name and icon of an app from its .desktop file, falling back to the process name.
pub fn app_display(app_id: &str, fallback: &str) -> (String, Option<String>) {
    match tm_core::apps::resolve(app_id) {
        Some(meta) => (meta.name, meta.icon),
        None => (fallback.to_owned(), None),
    }
}

/// Result of fetching system and user service lists.
pub struct ServiceLists {
    pub system: Result<Vec<tm_core::ServiceInfo>, ActionError>,
    pub user: Result<Vec<tm_core::ServiceInfo>, ActionError>,
    /// True when sample data is displayed.
    pub mock: bool,
    /// True when D-Bus could not be reached and sample data was used as fallback.
    pub dbus_fallback: bool,
}

fn mock_forced() -> bool {
    std::env::var("TM_MOCK").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn dbus_missing(r: &Result<Vec<tm_core::ServiceInfo>, ActionError>) -> bool {
    matches!(r, Err(ActionError::BusUnavailable(_)))
}

const KINDS: &[tm_core::UnitKind] = &[
    tm_core::UnitKind::Service,
    tm_core::UnitKind::Socket,
    tm_core::UnitKind::Timer,
];

/// Loads system and user units on a worker thread.
/// Uses sample data when `TM_MOCK=1` or when D-Bus is unreachable.
pub async fn service_lists() -> ServiceLists {
    let loaded = blocking(|| {
        let mock = mock_forced();
        if mock {
            ServiceLists {
                system: services::list_units_mock(ServiceScope::System, KINDS),
                user: services::list_units_mock(ServiceScope::User, KINDS),
                mock: true,
                dbus_fallback: false,
            }
        } else {
            ServiceLists {
                system: services::list_units(ServiceScope::System, KINDS),
                user: services::list_units(ServiceScope::User, KINDS),
                mock: false,
                dbus_fallback: false,
            }
        }
    })
    .await;
    let mut lists = match loaded {
        Ok(l) => l,
        Err(e) => {
            return ServiceLists {
                system: Err(e.clone()),
                user: Err(e),
                mock: false,
                dbus_fallback: false,
            }
        }
    };
    if !lists.mock && (dbus_missing(&lists.system) || dbus_missing(&lists.user)) {
        let system_missing = dbus_missing(&lists.system);
        let user_missing = dbus_missing(&lists.user);
        if let Ok((system, user)) = blocking(move || {
            (
                system_missing.then(|| services::list_units_mock(ServiceScope::System, KINDS)),
                user_missing.then(|| services::list_units_mock(ServiceScope::User, KINDS)),
            )
        })
        .await
        {
            if let Some(system) = system {
                lists.system = system;
            }
            if let Some(user) = user {
                lists.user = user;
            }
            lists.mock = true;
            lists.dbus_fallback = true;
        }
    }
    lists
}

/// True when sample data should be used for Performance and Processes.
pub fn use_mock_sampler() -> bool {
    mock_forced()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_unavailable_variant_triggers_fallback() {
        let err: Result<Vec<tm_core::ServiceInfo>, ActionError> =
            Err(ActionError::BusUnavailable("no bus".into()));
        assert!(dbus_missing(&err));
        let denied: Result<Vec<tm_core::ServiceInfo>, ActionError> =
            Err(ActionError::PermissionDenied);
        assert!(!dbus_missing(&denied));
    }
}
