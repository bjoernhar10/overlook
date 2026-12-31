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
    /// liefert deshalb Raten von 0. Prozesse sind bis M3 Beispieldaten.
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
            .expect("Sampler-Thread konnte nicht gestartet werden");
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
        *core = (*core + 6.0 * wave(tick, i)).clamp(0.0, 100.0);
    }
    if !s.cpu.per_core_pct.is_empty() {
        s.cpu.total_pct = s.cpu.per_core_pct.iter().sum::<f32>() / s.cpu.per_core_pct.len() as f32;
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
        d.read_bps = rate(d.read_bps, w);
        d.write_bps = rate(d.write_bps, w);
        d.busy_pct = (d.busy_pct * (1.0 + 0.3 * w)).clamp(0.0, 100.0);
    }
    for (i, n) in s.nets.iter_mut().enumerate() {
        n.rx_bps = rate(n.rx_bps, wave(tick, i + 2));
        n.tx_bps = rate(n.tx_bps, wave(tick, i + 4));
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
        p.cpu_pct = (p.cpu_pct * (1.0 + 0.3 * w)).clamp(0.0, 100.0);
        p.disk_bps = rate(p.disk_bps, w);
    }
}

/// Aktionen auf Prozessen. Alle Aktionen sind aktuell noch nicht implementiert
/// und verändern keine laufenden Prozesse.
pub mod procs {
    use crate::error::ActionError;

    /// Bittet den Prozess mit SIGTERM um ein reguläres Beenden.
    ///
    /// Gibt [ActionError::PermissionDenied] zurück, wenn Rechte fehlen, und
    /// [ActionError::NotFound], wenn der Prozess nicht mehr existiert.
    /// Vorerst: [ActionError::Unsupported].
    #[allow(unused_variables)]
    pub fn terminate(pid: i32) -> Result<(), ActionError> {
        Err(ActionError::Unsupported)
    }

    /// Beendet den Prozess sofort mit SIGKILL. Fehler wie bei [terminate].
    /// Vorerst: [ActionError::Unsupported].
    #[allow(unused_variables)]
    pub fn kill(pid: i32) -> Result<(), ActionError> {
        Err(ActionError::Unsupported)
    }

    /// Erzwingt das Beenden eines fremden Prozesses über tm-helper mit
    /// pkexec/polkit. Die UI sollte diese Funktion erst nach Bestätigung durch den
    /// Benutzer aufrufen. Später blockierend, daher nicht im UI-Thread aufrufen.
    /// Vorerst: [ActionError::Unsupported].
    #[allow(unused_variables)]
    pub fn kill_privileged(pid: i32) -> Result<(), ActionError> {
        Err(ActionError::Unsupported)
    }
}

/// systemd-Dienste des Systems und des aktuellen Benutzers.
///
/// Dienste werden nur bei Bedarf geladen, nicht mit jedem Snapshot. Später läuft
/// der Zugriff über zbus (systemd-D-Bus-API); Berechtigungsabfragen über polkit
/// übernimmt systemd selbst. Die Runtime bleibt intern gekapselt.
pub mod services {
    use crate::error::ActionError;
    use crate::mock::mock_services;
    use crate::model::{ServiceInfo, ServiceScope};

    /// Liefert alle Dienste des gewählten Bereichs. Zum Filtern dient
    /// [ServiceInfo::matches]. Vorerst: Beispieldaten.
    pub fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ActionError> {
        Ok(mock_services(scope))
    }

    /// Startet eine Unit, z. B. NetworkManager.service.
    /// Vorerst: [ActionError::Unsupported].
    #[allow(unused_variables)]
    pub fn start(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
        Err(ActionError::Unsupported)
    }

    /// Stoppt eine Unit. Vorerst: [ActionError::Unsupported].
    #[allow(unused_variables)]
    pub fn stop(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
        Err(ActionError::Unsupported)
    }

    /// Startet eine Unit neu. Vorerst: [ActionError::Unsupported].
    #[allow(unused_variables)]
    pub fn restart(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
        Err(ActionError::Unsupported)
    }
}
