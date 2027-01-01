//! Adapter between UI and backend process/service/sampler actions.
//!
//! All blocking calls run on `gio::spawn_blocking`. Thin adapter functions
//! isolate upcoming backend v0.2 APIs (`procs::details`, `procs::set_nice`,
//! `Sampler::set_interval`) so swapping to them is a single-site change.

use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Duration;

use gtk::{gio, glib};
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

/// Starts the backend sampler at a configured interval and returns its control
/// handle (for \`set_interval\` and \`history\`) plus the snapshot receiver.
pub fn start_sampler(interval: Duration) -> (Sampler, Receiver<Snapshot>) {
    let interval = Sampler::clamp_interval(interval);
    if use_mock_sampler() {
        Sampler::start_mock(interval)
    } else {
        Sampler::start(interval)
    }
}

/// Changes the sampling interval at runtime (clamped to the backend limits).
pub fn set_sampler_interval(sampler: &Sampler, interval: Duration) {
    sampler.set_interval(Sampler::clamp_interval(interval));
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
/// Metadata comes from \`tm_core::procs::details(pid)\`; live resource usage
/// comes from the latest \`ProcInfo\`. Missing values render as \`N/A\`.
#[derive(Clone, Debug, Default)]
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
    pub open_fds: Option<usize>,
    pub nice: Option<i32>,
    pub cgroup: Option<String>,
    pub unit: Option<String>,
    pub cpu_pct: Option<f32>,
    pub mem_bytes: Option<u64>,
    pub swap_bytes: Option<u64>,
    pub disk_bps: Option<u64>,
    pub gpu_pct: Option<f32>,
    pub gpu_mem_bytes: Option<u64>,
    /// Local start time, e.g. \`2027-01-01 05:12:40\`.
    pub start_time: Option<String>,
    /// True when \`procs::details\` could read the process.
    pub readable: bool,
}

fn non_empty(s: Option<String>) -> Option<String> {
    s.filter(|v| !v.trim().is_empty())
}

/// Formats a Unix timestamp (seconds, UTC) as local date and time.
pub fn format_local_time(unix_secs: u64) -> Option<String> {
    let dt = glib::DateTime::from_unix_local(i64::try_from(unix_secs).ok()?).ok()?;
    dt.format("%Y-%m-%d %H:%M:%S").ok().map(|s| s.to_string())
}

fn state_label(state: &str) -> Option<String> {
    let c = state.trim().chars().next()?;
    let text = match c {
        'R' => "Running",
        'S' => "Sleeping",
        'D' => "Uninterruptible sleep",
        'Z' => "Zombie",
        'T' => "Stopped",
        't' => "Tracing stop",
        'X' | 'x' => "Dead",
        'I' => "Idle",
        'P' => "Parked",
        _ => return Some(c.to_string()),
    };
    Some(format!("{text} ({c})"))
}

/// Builds the detail view model for \`pid\`. \`info\` is the latest snapshot entry
/// for resource usage and may be \`None\` if the process vanished.
pub fn process_details(pid: i32, info: Option<&ProcInfo>) -> ProcessDetails {
    let mut d = ProcessDetails {
        pid,
        name: info.map(|p| p.name.clone()).unwrap_or_default(),
        ppid: info.map(|p| p.ppid).unwrap_or(0),
        user: info.and_then(|p| p.user.clone()),
        cmdline: info.and_then(|p| non_empty(Some(p.cmdline.clone()))),
        cpu_pct: info.and_then(|p| p.cpu_pct),
        mem_bytes: info.map(|p| p.mem_bytes),
        swap_bytes: info.map(|p| p.swap_bytes),
        disk_bps: info.and_then(|p| p.disk_bps),
        gpu_pct: info.and_then(|p| p.gpu_pct),
        gpu_mem_bytes: info.and_then(|p| p.gpu_mem_bytes),
        ..Default::default()
    };
    if let Ok(det) = procs::details(pid) {
        d.readable = true;
        if !det.name.is_empty() {
            d.name = det.name;
        }
        d.ppid = det.ppid;
        if det.user.is_some() {
            d.user = det.user;
        }
        let cmd = det.cmdline.join(" ");
        if !cmd.trim().is_empty() {
            d.cmdline = Some(cmd);
        }
        d.exe = det.exe.map(|p| p.to_string_lossy().into_owned());
        d.cwd = det.cwd.map(|p| p.to_string_lossy().into_owned());
        d.state = state_label(&det.state);
        d.threads = Some(det.threads);
        d.open_fds = det.open_fds;
        d.nice = Some(det.nice);
        d.cgroup = non_empty(det.cgroup);
        d.unit = non_empty(det.unit);
        d.start_time = det.start_time_unix.and_then(format_local_time);
    }
    if d.name.is_empty() {
        d.name = format!("PID {pid}");
    }
    d
}

/// Priority presets offered in the "Change priority" submenu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    VeryHigh,
    High,
    Normal,
    Low,
    VeryLow,
}

impl Priority {
    pub const ALL: [Priority; 5] = [
        Priority::VeryHigh,
        Priority::High,
        Priority::Normal,
        Priority::Low,
        Priority::VeryLow,
    ];

    /// Nice value for this preset.
    pub fn nice(self) -> i32 {
        match self {
            Priority::VeryHigh => -15,
            Priority::High => -5,
            Priority::Normal => 0,
            Priority::Low => 5,
            Priority::VeryLow => 15,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Priority::VeryHigh => "Very high",
            Priority::High => "High",
            Priority::Normal => "Normal",
            Priority::Low => "Low",
            Priority::VeryLow => "Very low",
        }
    }

    /// Menu label including the nice value, e.g. \`High (-5)\`.
    pub fn menu_label(self) -> String {
        format!("{} ({})", self.label(), self.nice())
    }

    pub fn from_nice(nice: i32) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.nice() == nice)
    }

    /// Stable action target string.
    pub fn key(self) -> &'static str {
        match self {
            Priority::VeryHigh => "very-high",
            Priority::High => "high",
            Priority::Normal => "normal",
            Priority::Low => "low",
            Priority::VeryLow => "very-low",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }
}

pub const NICE_MIN: i32 = -20;
pub const NICE_MAX: i32 = 19;

/// Clamps a custom nice value into the valid range (-20..=19).
pub fn clamp_nice(nice: i32) -> i32 {
    nice.clamp(NICE_MIN, NICE_MAX)
}

/// Human readable priority, e.g. \`High (-5)\` or \`Custom (3)\`.
pub fn priority_text(nice: i32) -> String {
    match Priority::from_nice(nice) {
        Some(p) => p.menu_label(),
        None => format!("Custom ({nice})"),
    }
}

pub async fn set_nice(pid: i32, nice: i32) -> Result<(), ActionError> {
    let nice = clamp_nice(nice);
    blocking(move || procs::set_nice(pid, nice)).await?
}

/// Opens the folder of a process in the default file manager: the folder
/// containing \`details.exe\`, or \`details.cwd\` when the executable is unknown.
pub fn open_file_location(pid: i32) -> Result<(), String> {
    let det = procs::details(pid).ok();
    let exe = det.as_ref().and_then(|d| d.exe.clone());
    let cwd = det.as_ref().and_then(|d| d.cwd.clone());
    let dir: PathBuf = match exe.as_deref().and_then(Path::parent) {
        Some(parent) if parent.exists() => parent.to_path_buf(),
        _ => match cwd {
            Some(c) if c.exists() => c,
            _ => {
                return Err(if det.is_some() {
                    "Executable and working directory are not readable".to_owned()
                } else {
                    "No longer running".to_owned()
                })
            }
        },
    };
    let uri = format!("file://{}", dir.to_string_lossy());
    if gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE).is_ok() {
        return Ok(());
    }
    std::process::Command::new("xdg-open")
        .arg(&dir)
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

    #[test]
    fn priority_presets_map_to_nice_values_and_back() {
        let expected = [
            (Priority::VeryHigh, -15, "very-high", "Very high (-15)"),
            (Priority::High, -5, "high", "High (-5)"),
            (Priority::Normal, 0, "normal", "Normal (0)"),
            (Priority::Low, 5, "low", "Low (5)"),
            (Priority::VeryLow, 15, "very-low", "Very low (15)"),
        ];
        for (p, nice, key, label) in expected {
            assert_eq!(p.nice(), nice);
            assert_eq!(p.key(), key);
            assert_eq!(Priority::from_key(key), Some(p));
            assert_eq!(Priority::from_nice(nice), Some(p));
            assert_eq!(p.menu_label(), label);
        }
        assert_eq!(Priority::from_nice(3), None);
        assert_eq!(Priority::from_key("custom"), None);
        assert_eq!(priority_text(3), "Custom (3)");
        assert_eq!(priority_text(-5), "High (-5)");
    }

    #[test]
    fn custom_nice_is_clamped_to_valid_range() {
        assert_eq!(clamp_nice(-40), -20);
        assert_eq!(clamp_nice(25), 19);
        assert_eq!(clamp_nice(-20), -20);
        assert_eq!(clamp_nice(19), 19);
        assert_eq!(clamp_nice(7), 7);
    }

    #[test]
    fn process_state_labels_are_english() {
        assert_eq!(state_label("S").as_deref(), Some("Sleeping (S)"));
        assert_eq!(state_label("R").as_deref(), Some("Running (R)"));
        assert_eq!(state_label(""), None);
    }
}
