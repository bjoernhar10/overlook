//! Adapter between UI and backend process/service actions.
//!
//! All calls run on `gio::spawn_blocking` because privileged actions wait on
//! polkit dialogs and D-Bus calls can block.

use gtk::gio;
pub use tm_core::KillSignal;
use tm_core::{procs, services, ActionError, ServiceScope};

/// Single entry point for privileged process signals.
/// SIGTERM for "End", SIGKILL for "Force end".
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

pub async fn terminate(pid: i32) -> Result<(), ActionError> {
    blocking(move || procs::terminate(pid)).await?
}

pub async fn kill(pid: i32) -> Result<(), ActionError> {
    blocking(move || procs::kill(pid)).await?
}

pub async fn privileged_async(pid: i32, signal: KillSignal) -> Result<(), ActionError> {
    blocking(move || privileged(pid, signal)).await?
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
