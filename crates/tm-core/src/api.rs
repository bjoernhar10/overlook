//! Public API for tm-ui and tm-cli.
//!
//! All functions are synchronous or thread-based and do not require an async
//! runtime. [Sampler::start] / [Sampler::spawn] deliver real system metrics;
//! [Sampler::start_mock] / [Sampler::spawn_mock] deliver sample data.

use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::history::HistoryRing;
use crate::mock::mock_snapshot;
use crate::model::{HistorySample, HistoryWindow, Snapshot};

struct SamplerShared {
    interval: Mutex<Duration>,
    wake: Condvar,
    history: Mutex<HistoryRing>,
}

/// Handle to a background sampler thread that periodically collects hardware
/// and process metrics and maintains a 15-minute device-level history buffer.
#[derive(Clone)]
pub struct Sampler {
    shared: Arc<SamplerShared>,
}

impl Sampler {
    /// Minimum allowed runtime sampling interval (250 ms).
    pub const MIN_INTERVAL: Duration = Duration::from_millis(250);
    /// Maximum allowed runtime sampling interval (10 s).
    pub const MAX_INTERVAL: Duration = Duration::from_secs(10);

    /// Clamps a duration into the supported runtime interval range (250 ms..=10 s).
    pub fn clamp_interval(interval: Duration) -> Duration {
        interval.clamp(Self::MIN_INTERVAL, Self::MAX_INTERVAL)
    }

    /// Starts a background sampler thread for the running system and returns a
    /// [Sampler] control handle alongside the [Snapshot] receiver.
    ///
    /// The interval is clamped to [Self::MIN_INTERVAL]..=[Self::MAX_INTERVAL] and
    /// can be changed at runtime via [Sampler::set_interval]. Device-level samples
    /// are recorded in a time-based 15-minute ring buffer queryable via
    /// [Sampler::history].
    ///
    /// The thread exits as soon as the receiver is dropped.
    pub fn start(interval: Duration) -> (Self, Receiver<Snapshot>) {
        Self::start_with(Self::clamp_interval(interval), false)
    }

    /// Like [Sampler::start], but delivers varying mock snapshots without reading
    /// real hardware.
    pub fn start_mock(interval: Duration) -> (Self, Receiver<Snapshot>) {
        Self::start_with(Self::clamp_interval(interval), true)
    }

    /// Backwards-compatible convenience wrapper that returns only the [Snapshot]
    /// receiver. An interval of 0 is raised to 1 ms.
    pub fn spawn(interval: Duration) -> Receiver<Snapshot> {
        Self::start_with(interval.max(Duration::from_millis(1)), false).1
    }

    /// Backwards-compatible convenience wrapper for mock snapshots that returns
    /// only the [Snapshot] receiver.
    pub fn spawn_mock(interval: Duration) -> Receiver<Snapshot> {
        Self::start_with(interval.max(Duration::from_millis(1)), true).1
    }

    /// Adjusts the sampling interval at runtime. The value is clamped to
    /// [Self::MIN_INTERVAL]..=[Self::MAX_INTERVAL] (250 ms..=10 s).
    ///
    /// Wakes the sampler thread immediately if it is sleeping so shortening the
    /// interval takes effect without waiting for the previous period.
    pub fn set_interval(&self, interval: Duration) {
        let clamped = Self::clamp_interval(interval);
        let mut guard = self
            .shared
            .interval
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        *guard = clamped;
        self.shared.wake.notify_all();
    }

    /// Returns the currently configured sampling interval.
    pub fn interval(&self) -> Duration {
        *self
            .shared
            .interval
            .lock()
            .unwrap_or_else(|e| e.into_inner())
    }

    /// Returns device-level samples recorded within the requested [HistoryWindow]
    /// (last 1, 5, or 15 minutes), ordered oldest first.
    pub fn history(&self, window: HistoryWindow) -> Vec<HistorySample> {
        let now = Instant::now();
        let guard = self
            .shared
            .history
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        guard.window(now, window)
    }

    fn start_with(interval: Duration, mock: bool) -> (Self, Receiver<Snapshot>) {
        let (tx, rx) = mpsc::sync_channel(4);
        let shared = Arc::new(SamplerShared {
            interval: Mutex::new(interval),
            wake: Condvar::new(),
            history: Mutex::new(HistoryRing::new()),
        });
        let bg = Arc::clone(&shared);
        thread::Builder::new()
            .name("tm-sampler".into())
            .spawn(move || {
                let base = mock_snapshot();
                if !mock && crate::flatpak::is_flatpak() {
                    let initial = *bg.interval.lock().unwrap_or_else(|e| e.into_inner());
                    if let Ok(mut client) = crate::flatpak::GathererClient::spawn_host(initial) {
                        let mut last_interval = initial;
                        while let Some(snapshot) = client.next_snapshot() {
                            {
                                let mut ring = bg.history.lock().unwrap_or_else(|e| e.into_inner());
                                ring.push(Instant::now(), HistorySample::from(&snapshot));
                            }
                            if tx.send(snapshot).is_err() {
                                return;
                            }
                            let cur = *bg.interval.lock().unwrap_or_else(|e| e.into_inner());
                            if cur != last_interval {
                                client.set_interval(cur);
                                last_interval = cur;
                            }
                        }
                        // Gatherer exited (e.g. host spawn permission revoked); fall back to local Collector.
                    }
                }
                let mut collector = (!mock).then(crate::collect::Collector::new);
                let mut tick: u64 = 0;
                loop {
                    let started = Instant::now();
                    let snapshot = match collector.as_mut() {
                        Some(c) => c.sample(),
                        None => {
                            let mut snapshot = base.clone();
                            if tick > 0 {
                                vary(&mut snapshot, tick);
                            }
                            if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
                                snapshot.ts_ms = now.as_millis() as u64;
                            }
                            snapshot
                        }
                    };
                    {
                        let mut ring = bg.history.lock().unwrap_or_else(|e| e.into_inner());
                        ring.push(Instant::now(), HistorySample::from(&snapshot));
                    }
                    if tx.send(snapshot).is_err() {
                        break;
                    }
                    tick = tick.wrapping_add(1);
                    let mut guard = bg.interval.lock().unwrap_or_else(|e| e.into_inner());
                    loop {
                        let target = *guard;
                        let elapsed = started.elapsed();
                        let Some(rest) = target.checked_sub(elapsed) else {
                            break;
                        };
                        let (next_guard, timeout) = bg
                            .wake
                            .wait_timeout(guard, rest)
                            .unwrap_or_else(|e| e.into_inner());
                        guard = next_guard;
                        if timeout.timed_out() {
                            break;
                        }
                    }
                }
            })
            .expect("could not start the sampler thread");
        (Self { shared }, rx)
    }
}

fn wave(tick: u64, offset: usize) -> f32 {
    let phase = (tick % 10_000) as f32 * 0.7 + offset as f32 * 1.3;
    phase.sin()
}

fn rate(base: u64, w: f32) -> u64 {
    (base as f64 * (1.0 + 0.3 * f64::from(w))).round() as u64
}

fn vary(s: &mut Snapshot, tick: u64) {
    for (i, core) in s.cpu.per_core_pct.iter_mut().enumerate() {
        *core = core.map(|c| (c + 6.0 * wave(tick, i)).clamp(0.0, 100.0));
    }
    if !s.cpu.per_core_pct.is_empty() {
        let vals: Vec<f32> = s.cpu.per_core_pct.iter().flatten().copied().collect();
        s.cpu.total_pct = (!vals.is_empty()).then(|| vals.iter().sum::<f32>() / vals.len() as f32);
    }
    let w = wave(tick, 3);
    s.cpu.freq_mhz = s.cpu.freq_mhz.map(|f| (f as f32 + 150.0 * w) as u32);
    s.cpu.temp_c = s.cpu.temp_c.map(|t| t + 1.5 * w);

    let delta = (f64::from(wave(tick, 5)) * 256.0 * 1024.0 * 1024.0) as i64;
    s.mem.used_bytes = s
        .mem
        .used_bytes
        .saturating_add_signed(delta)
        .min(s.mem.total_bytes);
    s.mem.available_bytes = s.mem.total_bytes - s.mem.used_bytes;

    for (i, d) in s.disks.iter_mut().enumerate() {
        let w = wave(tick, i + 1);
        d.read_bps = d.read_bps.map(|v| rate(v, w));
        d.write_bps = d.write_bps.map(|v| rate(v, w));
        d.busy_pct = d.busy_pct.map(|b| (b * (1.0 + 0.3 * w)).clamp(0.0, 100.0));
    }
    for (i, n) in s.nets.iter_mut().enumerate() {
        n.rx_bps = n.rx_bps.map(|v| rate(v, wave(tick, i + 2)));
        n.tx_bps = n.tx_bps.map(|v| rate(v, wave(tick, i + 4)));
    }
    for g in &mut s.gpus {
        let w = wave(tick, 7);
        g.util_pct = g.util_pct.map(|u| (u + 2.0 * w).clamp(0.0, 100.0));
        g.power_w = g.power_w.map(|p| p + 1.2 * w);
        g.temp_c = g.temp_c.map(|t| t + w);
        g.clock_mhz = g.clock_mhz.map(|c| (c as f32 + 50.0 * w) as u32);
    }
    for (i, p) in s.processes.iter_mut().enumerate() {
        let w = wave(tick, i);
        p.cpu_pct = p.cpu_pct.map(|c| (c * (1.0 + 0.3 * w)).clamp(0.0, 100.0));
        p.disk_bps = p.disk_bps.map(|v| rate(v, w));
    }
}

/// Process inspection and control actions.
pub mod procs {
    use std::process::Command;

    use nix::errno::Errno;
    use nix::sys::signal::{kill as send_signal, Signal};
    use nix::unistd::Pid;

    use crate::error::ActionError;

    pub use crate::proc_details::{details, details_in, sockets, sockets_in};

    /// Default path of the privileged helper as expected by the polkit policy (exec.path).
    pub const DEFAULT_HELPER_PATH: &str = "/usr/lib/overlook/tm-helper";

    /// Signal used to end a process.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum KillSignal {
        /// SIGTERM: graceful termination.
        Term,
        /// SIGKILL: immediate termination.
        Kill,
    }

    impl KillSignal {
        fn arg(self) -> &'static str {
            match self {
                KillSignal::Term => "TERM",
                KillSignal::Kill => "KILL",
            }
        }
    }

    const PF_KTHREAD: u64 = 0x0020_0000;

    /// Checks via `/proc/<pid>/stat` whether the process is a kernel thread:
    /// kthreadd (PID 2), child of PID 2, or PF_KTHREAD set.
    /// Unreadable or missing files are not treated as kernel threads.
    pub(crate) fn is_kernel_thread(pid: i32) -> bool {
        if pid == 2 {
            return true;
        }
        let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return false;
        };
        let Some(close) = text.rfind(')') else {
            return false;
        };
        let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
        let ppid = rest.get(1).and_then(|v| v.parse::<i32>().ok());
        let flags = rest.get(6).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        ppid == Some(2) || flags & PF_KTHREAD != 0
    }

    /// PID 1 (init), the current process, and kernel threads are never terminated.
    fn check_pid(pid: i32) -> Result<(), ActionError> {
        if pid <= 1 || pid == std::process::id() as i32 || is_kernel_thread(pid) {
            return Err(ActionError::Other("refused".into()));
        }
        Ok(())
    }

    /// Strict validation for renice: PID > 1, not a kernel thread, nice in -20..=19.
    fn check_renice(pid: i32, nice: i32) -> Result<(), ActionError> {
        if !(-20..=19).contains(&nice) {
            return Err(ActionError::Other(
                "nice value must be between -20 and 19".into(),
            ));
        }
        if pid <= 1 || is_kernel_thread(pid) {
            return Err(ActionError::Other("refused".into()));
        }
        Ok(())
    }

    fn signal(pid: i32, sig: Signal) -> Result<(), ActionError> {
        check_pid(pid)?;
        send_signal(Pid::from_raw(pid), sig).map_err(|e| match e {
            Errno::EPERM => ActionError::PermissionDenied,
            Errno::ESRCH => ActionError::NotFound,
            other => ActionError::Other(other.to_string()),
        })
    }

    /// Requests graceful termination of `pid` with SIGTERM.
    ///
    /// Errors: [ActionError::PermissionDenied] on missing permission,
    /// [ActionError::NotFound] if the process no longer exists, and
    /// [ActionError::Other] with `"refused"` for PID <= 1, the current process,
    /// and kernel threads.
    pub fn terminate(pid: i32) -> Result<(), ActionError> {
        signal(pid, Signal::SIGTERM)
    }

    /// Terminates `pid` immediately with SIGKILL. Errors match [terminate].
    pub fn kill(pid: i32) -> Result<(), ActionError> {
        signal(pid, Signal::SIGKILL)
    }

    /// Path to the privileged helper.
    ///
    /// In debug and test builds it may be overridden via the `TM_HELPER_PATH`
    /// environment variable. Release builds always use [DEFAULT_HELPER_PATH] so
    /// the executed binary matches `exec.path` in the polkit policy.
    pub fn helper_path() -> std::path::PathBuf {
        #[cfg(any(test, debug_assertions))]
        if let Some(p) = std::env::var_os("TM_HELPER_PATH").filter(|v| !v.is_empty()) {
            return p.into();
        }
        DEFAULT_HELPER_PATH.into()
    }

    fn map_helper_status(status: std::process::ExitStatus) -> Result<(), ActionError> {
        match status.code() {
            Some(0) => Ok(()),
            Some(126) | Some(127) | Some(6) => Err(ActionError::PermissionDenied),
            Some(5) => Err(ActionError::NotFound),
            Some(4) => Err(ActionError::Other("refused".into())),
            Some(code) => Err(ActionError::Other(format!("tm-helper exit code {code}"))),
            None => Err(ActionError::Other("pkexec terminated by a signal".into())),
        }
    }

    /// Ends another user's process with the chosen signal via `pkexec` and
    /// `tm-helper`. polkit prompts for the administrator password. Blocks until
    /// the dialog finishes, so do not call on the UI thread.
    pub fn signal_privileged(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
        check_pid(pid)?;
        let status = Command::new("pkexec")
            .arg(helper_path())
            .arg("kill")
            .arg(pid.to_string())
            .arg(signal.arg())
            .status()
            .map_err(|e| ActionError::Other(format!("could not start pkexec: {e}")))?;
        map_helper_status(status)
    }

    /// Ends another user's process with SIGKILL via `pkexec` and `tm-helper`.
    pub fn kill_privileged(pid: i32) -> Result<(), ActionError> {
        signal_privileged(pid, KillSignal::Kill)
    }

    /// Requests graceful termination of another user's process via `pkexec` and `tm-helper`.
    pub fn terminate_privileged(pid: i32) -> Result<(), ActionError> {
        signal_privileged(pid, KillSignal::Term)
    }

    /// Changes the scheduling nice value of `pid` (`-20..=19`).
    ///
    /// First tries `setpriority(PRIO_PROCESS, pid, nice)` directly, which succeeds
    /// without elevation when lowering priority on own processes. If the kernel
    /// denies permission (raising priority or targeting another user's process),
    /// falls back to `pkexec` + `tm-helper renice <pid> <nice>` (polkit action
    /// `io.github.bjoernhar10.overlook.renice`).
    pub fn set_nice(pid: i32, nice: i32) -> Result<(), ActionError> {
        check_renice(pid, nice)?;
        // SAFETY: setpriority is a standard POSIX syscall taking scalar arguments.
        let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice) };
        if rc == 0 {
            return Ok(());
        }
        match Errno::last() {
            Errno::ESRCH => Err(ActionError::NotFound),
            Errno::EACCES | Errno::EPERM => set_nice_privileged(pid, nice),
            other => Err(ActionError::Other(other.to_string())),
        }
    }

    /// Changes the nice value of `pid` directly through `pkexec` and `tm-helper renice`.
    pub fn set_nice_privileged(pid: i32, nice: i32) -> Result<(), ActionError> {
        check_renice(pid, nice)?;
        let status = Command::new("pkexec")
            .arg(helper_path())
            .arg("renice")
            .arg(pid.to_string())
            .arg(nice.to_string())
            .status()
            .map_err(|e| ActionError::Other(format!("could not start pkexec: {e}")))?;
        map_helper_status(status)
    }

    /// Enables reading `/proc/<pid>/io` and DRM fdinfo of other users' processes
    /// through `pkexec` and `tm-helper read-procs`.
    ///
    /// polkit asks for the administrator password once (action
    /// `io.github.bjoernhar10.overlook.read-procs`, `auth_admin_keep`). The helper
    /// stays running as a child process and is asked for a fresh snapshot on every
    /// sample. Blocks until the dialog is answered, so do not call it on the UI
    /// thread. Opt-in: without this call, values that cannot be read stay `None`.
    ///
    /// Returns [ActionError::PermissionDenied] if authentication fails or is
    /// cancelled. Calling it again while enabled does nothing and succeeds.
    pub fn enable_privileged_reads() -> Result<(), ActionError> {
        crate::collect::privread::enable()
    }

    /// Stops the privileged helper started by [enable_privileged_reads].
    pub fn disable_privileged_reads() {
        crate::collect::privread::disable()
    }

    /// True if privileged reads are enabled and the helper is running.
    pub fn privileged_reads_enabled() -> bool {
        crate::collect::privread::is_enabled()
    }
}

/// System and user systemd units via D-Bus.
///
/// Units are loaded on demand, not with every snapshot.
/// Permission prompts via polkit are handled by systemd itself.
pub mod services {
    pub use crate::systemd::*;
}
