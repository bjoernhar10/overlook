//! Adapter zwischen UI und Prozess-/Dienstaktionen des Backends.
//!
//! Alle Aufrufe laufen über `gio::spawn_blocking`, weil privilegierte Aktionen
//! auf den polkit-Dialog warten und damit blockieren.

use gtk::gio;
use tm_core::{procs, services, ActionError, ServiceScope};

/// Signal für privilegierte Prozessaktionen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillSignal {
    Term,
    Kill,
}

/// Einzige Stelle, die privilegierte Prozessaktionen aufruft.
///
/// Das Backend auf main bietet derzeit nur kill_privileged(pid) (SIGKILL).
/// Sobald procs::terminate_privileged(pid) (SIGTERM) bzw.
/// procs::signal_privileged(pid, KillSignal) auf main sind, wird hier nach
/// signal verzweigt: Term => terminate_privileged, Kill => kill_privileged.
pub fn privileged(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
    match signal {
        KillSignal::Term | KillSignal::Kill => procs::kill_privileged(pid),
    }
}

async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, ActionError> {
    gio::spawn_blocking(f)
        .await
        .map_err(|_| ActionError::Other("Aktion wurde abgebrochen".into()))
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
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
    })
    .await?
}

/// Anzeigename und Icon einer App. Bis `tm_core::apps::resolve` auf `main`
/// verfügbar ist, wird der Prozessname verwendet.
pub fn app_display(app_id: &str, fallback: &str) -> (String, Option<String>) {
    let _ = app_id;
    // Später: tm_core::apps::resolve(app_id).map(|m| (m.name, m.icon))
    (fallback.to_owned(), None)
}
