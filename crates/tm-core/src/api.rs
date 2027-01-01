//! Öffentliche Schnittstelle für tm-ui und tm-cli.
//!
//! Alle Funktionen sind derzeit synchron bzw. threadbasiert und benötigen keine
//! Async-Runtime. Sampler::spawn liefert echte Messwerte, spawn_mock Beispieldaten.

use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::mock::mock_snapshot;
use crate::model::Snapshot;

/// Regelmäßige Erfassung von Hardware- und Prozessdaten.
pub struct Sampler;

impl Sampler {
    /// Startet einen Hintergrund-Thread und liefert sofort den ersten [Snapshot],
    /// danach jeweils einen pro interval. Empfohlen ist eine Sekunde;
    /// ein Intervall von 0 wird auf 1 ms angehoben.
    ///
    /// Der Thread endet, sobald der Empfänger verworfen wird. Liest der Empfänger
    /// zu langsam, wartet der Thread (begrenzter Kanal mit 4 Snapshots).
    ///
    /// Liefert echte Messwerte des laufenden Systems. Raten (CPU-Auslastung,
    /// Byte/s, busy_pct) beziehen sich auf den vorherigen Tick; der erste Tick
    /// liefert deshalb Raten von 0. Prozesse sind echte Prozessdaten.
    /// Fehler einzelner Collectoren lassen das betroffene Feld leer bzw. None.
    /// Für Beispieldaten siehe [Sampler::spawn_mock].
    /// Den Verlauf (z. B. 60 Sekunden) speichert die UI selbst; Geräte werden über
    /// ihre stabile ID zugeordnet.
    pub fn spawn(interval: Duration) -> Receiver<Snapshot> {
        Self::spawn_with(interval, false)
    }

    /// Wie [Sampler::spawn], liefert aber den Mock-Snapshot mit leicht
    /// veränderten Werten, damit sich Graphen ohne echte Hardware bewegen.
    pub fn spawn_mock(interval: Duration) -> Receiver<Snapshot> {
        Self::spawn_with(interval, true)
    }

    fn spawn_with(interval: Duration, mock: bool) -> Receiver<Snapshot> {
        let (tx, rx) = mpsc::sync_channel(4);
        let interval = interval.max(Duration::from_millis(1));
        thread::Builder::new()
            .name("tm-sampler".into())
            .spawn(move || {
                let base = mock_snapshot();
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
                    if tx.send(snapshot).is_err() {
                        break;
                    }
                    tick = tick.wrapping_add(1);
                    if let Some(rest) = interval.checked_sub(started.elapsed()) {
                        thread::sleep(rest);
                    }
                }
            })
            .expect("could not start the sampler thread");
        rx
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

/// Aktionen auf Prozessen.
pub mod procs {
    use std::process::Command;

    use nix::errno::Errno;
    use nix::sys::signal::{kill as send_signal, Signal};
    use nix::unistd::Pid;

    use crate::error::ActionError;

    /// Standardpfad des Helpers, wie von der polkit-Policy (exec.path) erwartet.
    pub const DEFAULT_HELPER_PATH: &str = "/usr/lib/overlook/tm-helper";

    /// Signal für das Beenden eines Prozesses.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum KillSignal {
        /// SIGTERM: reguläres Beenden.
        Term,
        /// SIGKILL: sofortiges Beenden.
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

    /// Prüft anhand von /proc/<pid>/stat, ob der Prozess ein Kernel-Thread ist:
    /// kthreadd (PID 2), Elternprozess 2 oder gesetztes PF_KTHREAD.
    /// Nicht lesbare oder fehlende Dateien gelten nicht als Kernel-Thread.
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

    /// PID 1 (init), der eigene Prozess und Kernel-Threads werden nie beendet.
    fn check_pid(pid: i32) -> Result<(), ActionError> {
        if pid <= 1 || pid == std::process::id() as i32 || is_kernel_thread(pid) {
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

    /// Bittet den Prozess mit SIGTERM um ein reguläres Beenden.
    ///
    /// Fehler: [ActionError::PermissionDenied] bei fehlenden Rechten,
    /// [ActionError::NotFound], wenn der Prozess nicht mehr existiert, und
    /// [ActionError::Other] mit "refused" für PID <= 1, den eigenen Prozess
    /// und Kernel-Threads.
    pub fn terminate(pid: i32) -> Result<(), ActionError> {
        signal(pid, Signal::SIGTERM)
    }

    /// Beendet den Prozess sofort mit SIGKILL. Fehler wie bei [terminate].
    pub fn kill(pid: i32) -> Result<(), ActionError> {
        signal(pid, Signal::SIGKILL)
    }

    /// Pfad des Helpers.
    ///
    /// In Debug- und Test-Builds kann er über die Umgebungsvariable
    /// TM_HELPER_PATH überschrieben werden. In Release-Builds wird immer
    /// [DEFAULT_HELPER_PATH] verwendet, damit der tatsächlich ausgeführte
    /// Helper dem in der polkit-Policy hinterlegten exec.path entspricht.
    pub fn helper_path() -> std::path::PathBuf {
        #[cfg(any(test, debug_assertions))]
        if let Some(p) = std::env::var_os("TM_HELPER_PATH").filter(|v| !v.is_empty()) {
            return p.into();
        }
        DEFAULT_HELPER_PATH.into()
    }

    /// Beendet einen fremden Prozess mit dem gewählten Signal über pkexec und
    /// tm-helper. polkit fragt dabei nach dem Administratorpasswort. Blockiert
    /// bis der Dialog beendet ist, daher nicht im UI-Thread aufrufen. Erst nach
    /// Bestätigung durch den Benutzer aufrufen.
    ///
    /// Abbruch oder fehlgeschlagene Authentifizierung (pkexec Exit 126/127)
    /// ergibt [ActionError::PermissionDenied]. Die Exitcodes des Helpers:
    /// 3 ungültige PID, 4 verweigert, 5 Prozess nicht gefunden, 6 keine Berechtigung.
    pub fn signal_privileged(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
        check_pid(pid)?;
        let status = Command::new("pkexec")
            .arg(helper_path())
            .arg("kill")
            .arg(pid.to_string())
            .arg(signal.arg())
            .status()
            .map_err(|e| ActionError::Other(format!("could not start pkexec: {e}")))?;
        match status.code() {
            Some(0) => Ok(()),
            Some(126) | Some(127) | Some(6) => Err(ActionError::PermissionDenied),
            Some(5) => Err(ActionError::NotFound),
            Some(4) => Err(ActionError::Other("refused".into())),
            Some(code) => Err(ActionError::Other(format!("tm-helper Exitcode {code}"))),
            None => Err(ActionError::Other("pkexec terminated by a signal".into())),
        }
    }

    /// Beendet einen fremden Prozess per SIGKILL über pkexec und tm-helper.
    /// Siehe [signal_privileged].
    pub fn kill_privileged(pid: i32) -> Result<(), ActionError> {
        signal_privileged(pid, KillSignal::Kill)
    }

    /// Bittet einen fremden Prozess per SIGTERM über pkexec und tm-helper um
    /// ein reguläres Beenden. Siehe [signal_privileged].
    pub fn terminate_privileged(pid: i32) -> Result<(), ActionError> {
        signal_privileged(pid, KillSignal::Term)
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

/// systemd-Dienste des Systems und des aktuellen Benutzers über D-Bus.
///
/// Dienste werden nur bei Bedarf geladen, nicht mit jedem Snapshot.
/// Berechtigungsabfragen über polkit übernimmt systemd selbst.
pub mod services {
    pub use crate::systemd::*;
}
