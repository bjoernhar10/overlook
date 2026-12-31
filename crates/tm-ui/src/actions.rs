//! Adapter zwischen UI und Prozess-/Dienstaktionen des Backends.
//!
//! Alle Aufrufe laufen über `gio::spawn_blocking`, weil privilegierte Aktionen
//! auf den polkit-Dialog warten und damit blockieren.

use gtk::gio;
pub use tm_core::KillSignal;
use tm_core::{procs, services, ActionError, ServiceScope};

/// Einzige Stelle, die privilegierte Prozessaktionen aufruft.
/// SIGTERM für "Beenden", SIGKILL für "Beenden erzwingen".
pub fn privileged(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
    procs::signal_privileged(pid, signal)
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

/// Anzeigename und Icon einer App aus der .desktop-Datei, sonst der Prozessname.
pub fn app_display(app_id: &str, fallback: &str) -> (String, Option<String>) {
    match tm_core::apps::resolve(app_id) {
        Some(meta) => (meta.name, meta.icon),
        None => (fallback.to_owned(), None),
    }
}

/// Ergebnis eines Dienstlisten-Abrufs.
pub struct ServiceLists {
    pub system: Result<Vec<tm_core::ServiceInfo>, ActionError>,
    pub user: Result<Vec<tm_core::ServiceInfo>, ActionError>,
    /// true, wenn Beispieldaten verwendet werden.
    pub mock: bool,
    /// true, wenn D-Bus nicht erreichbar ist und deshalb Beispieldaten kommen.
    pub dbus_fallback: bool,
}

fn mock_forced() -> bool {
    std::env::var("TM_MOCK").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
}

fn dbus_missing(r: &Result<Vec<tm_core::ServiceInfo>, ActionError>) -> bool {
    matches!(r, Err(ActionError::Other(s)) if s.contains("D-Bus nicht erreichbar"))
}

/// Lädt System- und Benutzerdienste im Hintergrund.
/// Mit TM_MOCK=1 oder wenn D-Bus nicht erreichbar ist, kommen Beispieldaten.
const KINDS: &[tm_core::UnitKind] = &[
    tm_core::UnitKind::Service,
    tm_core::UnitKind::Socket,
    tm_core::UnitKind::Timer,
];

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

/// true, wenn Beispieldaten für die Leistungs- und Prozessansicht gewünscht sind.
pub fn use_mock_sampler() -> bool {
    mock_forced()
}
