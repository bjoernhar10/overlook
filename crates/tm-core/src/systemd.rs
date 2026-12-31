//! systemd-Dienste über D-Bus (zbus).
//!
//! Nach außen ist alles blockierend; intern läuft die asynchrone zbus-API,
//! die mit async-io blockierend ausgeführt wird. Es wird keine Tokio-Runtime benötigt.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use zbus::proxy::MethodFlags;
use zbus::Connection;
use zbus::OwnedObjectPath;

use crate::error::ActionError;
use crate::mock::mock_services;
use crate::model::{ServiceInfo, ServiceScope};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER_IFACE: &str = "org.freedesktop.systemd1.Manager";
const SERVICE_IFACE: &str = "org.freedesktop.systemd1.Service";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

type UnitRow = (
    String,
    String,
    String,
    String,
    String,
    String,
    OwnedObjectPath,
    u32,
    String,
    OwnedObjectPath,
);

/// Geladene Unit aus ListUnits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LoadedUnit {
    pub name: String,
    pub description: String,
    pub active_state: String,
    pub sub_state: String,
    pub path: String,
}

/// Prüft einen Unit-Namen: nur Zeichen aus A-Za-z0-9:_.@- und Endung .service.
pub fn valid_unit_name(name: &str) -> bool {
    name.len() > ".service".len()
        && name.ends_with(".service")
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.' | '@' | '-'))
}

fn check_name(name: &str) -> Result<(), ActionError> {
    if valid_unit_name(name) {
        Ok(())
    } else {
        Err(ActionError::Other("invalid unit name".into()))
    }
}

/// Ordnet einen D-Bus-Fehlernamen samt Beschreibung einem [ActionError] zu.
pub(crate) fn map_dbus_error(name: &str, message: &str) -> ActionError {
    let lower = message.to_ascii_lowercase();
    if name == "org.freedesktop.DBus.Error.AccessDenied"
        || name == "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired"
        || name == "org.freedesktop.DBus.Error.AuthFailed"
        || lower.contains("access denied")
        || lower.contains("permission denied")
        || lower.contains("authentication required")
    {
        return ActionError::PermissionDenied;
    }
    if name.ends_with(".NoSuchUnit")
        || lower.contains("not loaded")
        || lower.contains("no such unit")
        || lower.contains("could not find unit")
    {
        return ActionError::NotFound;
    }
    if name == "org.freedesktop.DBus.Error.ServiceUnknown"
        || name == "org.freedesktop.DBus.Error.NameHasNoOwner"
        || name == "org.freedesktop.DBus.Error.NoServer"
    {
        return ActionError::Other(format!("systemd über D-Bus nicht erreichbar ({name})"));
    }
    if message.is_empty() {
        ActionError::Other(name.to_string())
    } else {
        ActionError::Other(format!("{name}: {message}"))
    }
}

fn map_zbus_error(err: zbus::Error) -> ActionError {
    match &err {
        zbus::Error::MethodError(name, detail, _) => {
            map_dbus_error(name.as_str(), detail.as_deref().unwrap_or(""))
        }
        zbus::Error::FDO(fdo) => match fdo.as_ref() {
            zbus::fdo::Error::AccessDenied(_) => ActionError::PermissionDenied,
            zbus::fdo::Error::InteractiveAuthorizationRequired(_) => ActionError::PermissionDenied,
            zbus::fdo::Error::ServiceUnknown(_)
            | zbus::fdo::Error::NameHasNoOwner(_)
            | zbus::fdo::Error::SpawnChildExited(_)
            | zbus::fdo::Error::SpawnFailed(_) => {
                ActionError::Other(format!("systemd über D-Bus nicht erreichbar: {err}"))
            }
            other => map_dbus_error("", &other.to_string()),
        },
        zbus::Error::Connection(_, _) | zbus::Error::InputOutput(_) | zbus::Error::Address(_) => {
            ActionError::Other(format!("D-Bus nicht erreichbar: {err}"))
        }
        zbus::Error::Failure(msg)
            if msg.contains("exited with status") || msg.contains("activat") =>
        {
            ActionError::Other(format!("systemd über D-Bus nicht erreichbar: {msg}"))
        }
        other => ActionError::Other(other.to_string()),
    }
}

async fn with_timeout<T>(fut: impl Future<Output = T>, d: Duration) -> Option<T> {
    let mut fut = std::pin::pin!(fut);
    let mut timer = async_io::Timer::after(d);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(v) = fut.as_mut().poll(cx) {
            return Poll::Ready(Some(v));
        }
        if Pin::new(&mut timer).poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}

async fn connect(scope: ServiceScope) -> Result<Connection, ActionError> {
    let fut = async {
        match scope {
            ServiceScope::System => Connection::system().await,
            ServiceScope::User => Connection::session().await,
        }
    };
    match with_timeout(fut, CONNECT_TIMEOUT).await {
        Some(Ok(c)) => Ok(c),
        Some(Err(e)) => Err(map_zbus_error(e)),
        None => Err(ActionError::Other(
            "Zeitüberschreitung beim Verbinden mit D-Bus".into(),
        )),
    }
}

async fn manager(conn: &Connection) -> Result<zbus::Proxy<'static>, ActionError> {
    zbus::Proxy::new_owned(conn.clone(), SYSTEMD, MANAGER_PATH, MANAGER_IFACE)
        .await
        .map_err(map_zbus_error)
}

/// Führt ListUnits und ListUnitFiles zusammen. Auch nicht geladene Units erscheinen.
pub(crate) fn merge_units(
    loaded: Vec<LoadedUnit>,
    files: Vec<(String, String)>,
    props: &BTreeMap<String, (Option<i32>, Option<u64>)>,
) -> Vec<ServiceInfo> {
    let mut map: BTreeMap<String, ServiceInfo> = BTreeMap::new();
    for (path, state) in files {
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        if !name.ends_with(".service") || name.ends_with("@.service") {
            continue;
        }
        map.insert(
            name.clone(),
            ServiceInfo {
                description: name.clone(),
                name,
                active_state: "inactive".into(),
                sub_state: "dead".into(),
                unit_file_state: state,
                pid: None,
                mem_bytes: None,
            },
        );
    }
    for u in loaded {
        if !u.name.ends_with(".service") {
            continue;
        }
        let (pid, mem) = props.get(&u.name).copied().unwrap_or((None, None));
        let entry = map.entry(u.name.clone()).or_insert_with(|| ServiceInfo {
            name: u.name.clone(),
            description: u.name.clone(),
            active_state: "inactive".into(),
            sub_state: "dead".into(),
            unit_file_state: String::new(),
            pid: None,
            mem_bytes: None,
        });
        if !u.description.is_empty() {
            entry.description = u.description;
        }
        entry.active_state = u.active_state;
        entry.sub_state = u.sub_state;
        entry.pid = pid;
        entry.mem_bytes = mem;
    }
    map.into_values().collect()
}

async fn unit_props(conn: &Connection, path: &str) -> (Option<i32>, Option<u64>) {
    let Ok(proxy) = zbus::Proxy::new(conn, SYSTEMD, path.to_string(), SERVICE_IFACE).await else {
        return (None, None);
    };
    let pid = proxy
        .get_property::<u32>("MainPID")
        .await
        .ok()
        .filter(|p| *p != 0)
        .map(|p| p as i32);
    let mem = proxy
        .get_property::<u64>("MemoryCurrent")
        .await
        .ok()
        .filter(|m| *m != u64::MAX);
    (pid, mem)
}

async fn join_all<T>(futs: impl Iterator<Item = impl Future<Output = T>>) -> Vec<T> {
    let mut pinned: Vec<Pin<Box<dyn Future<Output = T> + '_>>> = futs
        .map(|f| Box::pin(f) as Pin<Box<dyn Future<Output = T> + '_>>)
        .collect();
    let mut out: Vec<Option<T>> = (0..pinned.len()).map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut done = true;
        for (i, f) in pinned.iter_mut().enumerate() {
            if out[i].is_none() {
                if let Poll::Ready(v) = f.as_mut().poll(cx) {
                    out[i] = Some(v);
                } else {
                    done = false;
                }
            }
        }
        if done {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
    .await;
    out.into_iter().flatten().collect()
}

async fn list_async(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ActionError> {
    let conn = connect(scope).await?;
    let mgr = manager(&conn).await?;
    let units: Vec<UnitRow> = mgr.call("ListUnits", &()).await.map_err(map_zbus_error)?;
    let files: Vec<(String, String)> = mgr
        .call("ListUnitFiles", &())
        .await
        .map_err(map_zbus_error)?;

    let loaded: Vec<LoadedUnit> = units
        .into_iter()
        .map(|u| LoadedUnit {
            name: u.0,
            description: u.1,
            active_state: u.3,
            sub_state: u.4,
            path: u.6.to_string(),
        })
        .collect();

    // MainPID/MemoryCurrent nur für geladene, aktive Dienste; parallel abrufen.
    let targets: Vec<(String, String)> = loaded
        .iter()
        .filter(|u| u.name.ends_with(".service") && u.active_state == "active")
        .map(|u| (u.name.clone(), u.path.clone()))
        .collect();
    let mut props = BTreeMap::new();
    for chunk in targets.chunks(32) {
        let results = join_all(chunk.iter().map(|(name, path)| {
            let conn = conn.clone();
            let name = name.clone();
            let path = path.clone();
            async move { (name, unit_props(&conn, &path).await) }
        }))
        .await;
        props.extend(results);
    }
    Ok(merge_units(loaded, files, &props))
}

async fn unit_action(scope: ServiceScope, name: &str, method: &str) -> Result<(), ActionError> {
    check_name(name)?;
    let conn = connect(scope).await?;
    let mgr = manager(&conn).await?;
    let body = (name, "replace");
    let call = mgr.call_with_flags::<_, _, OwnedObjectPath>(
        method,
        MethodFlags::ALLOW_INTERACTIVE_AUTH,
        &body,
    );
    match with_timeout(call, CALL_TIMEOUT).await {
        Some(Ok(_)) => Ok(()),
        Some(Err(e)) => Err(map_zbus_error(e)),
        None => Err(ActionError::Other(
            "Zeitüberschreitung bei systemd-Aufruf".into(),
        )),
    }
}

async fn unit_files_action(
    scope: ServiceScope,
    name: &str,
    method: &str,
) -> Result<(), ActionError> {
    check_name(name)?;
    let conn = connect(scope).await?;
    let mgr = manager(&conn).await?;
    let flags = MethodFlags::ALLOW_INTERACTIVE_AUTH;
    let call = async {
        if method == "EnableUnitFiles" {
            let body = (vec![name], false, true);
            mgr.call_with_flags::<_, _, (bool, Vec<(String, String, String)>)>(method, flags, &body)
                .await
                .map(|_| ())
        } else {
            let body = (vec![name], false);
            mgr.call_with_flags::<_, _, Vec<(String, String, String)>>(method, flags, &body)
                .await
                .map(|_| ())
        }
    };
    match with_timeout(call, CALL_TIMEOUT).await {
        Some(Ok(())) => {}
        Some(Err(e)) => return Err(map_zbus_error(e)),
        None => {
            return Err(ActionError::Other(
                "Zeitüberschreitung bei systemd-Aufruf".into(),
            ))
        }
    }
    let reload = mgr.call_with_flags::<_, _, ()>("Reload", flags, &());
    match with_timeout(reload, CALL_TIMEOUT).await {
        Some(Ok(_)) => Ok(()),
        Some(Err(e)) => Err(map_zbus_error(e)),
        None => Err(ActionError::Other(
            "Zeitüberschreitung bei systemd-Aufruf".into(),
        )),
    }
}

/// Liefert alle Dienste des gewählten Bereichs von systemd über D-Bus.
///
/// Ist kein Bus oder kein systemd erreichbar, wird ein Fehler geliefert, kein Panic.
pub fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ActionError> {
    async_io::block_on(list_async(scope))
}

/// Beispieldienste für Entwicklung und Tests ohne systemd.
pub fn list_mock(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ActionError> {
    Ok(mock_services(scope))
}

/// Startet eine Unit, z. B. NetworkManager.service.
pub fn start(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_action(scope, name, "StartUnit"))
}

/// Stoppt eine Unit.
pub fn stop(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_action(scope, name, "StopUnit"))
}

/// Startet eine Unit neu.
pub fn restart(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_action(scope, name, "RestartUnit"))
}

/// Aktiviert eine Unit (EnableUnitFiles) und lädt systemd neu.
pub fn enable(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_files_action(scope, name, "EnableUnitFiles"))
}

/// Deaktiviert eine Unit (DisableUnitFiles) und lädt systemd neu.
pub fn disable(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_files_action(scope, name, "DisableUnitFiles"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ServiceFilter;

    fn loaded(name: &str, desc: &str, active: &str, sub: &str) -> LoadedUnit {
        LoadedUnit {
            name: name.into(),
            description: desc.into(),
            active_state: active.into(),
            sub_state: sub.into(),
            path: "/org/freedesktop/systemd1/unit/x".into(),
        }
    }

    #[test]
    fn merge_keeps_unloaded_units_and_sorts_by_name() {
        let files = vec![
            (
                "/usr/lib/systemd/system/zeta.service".into(),
                "disabled".into(),
            ),
            (
                "/usr/lib/systemd/system/alpha.service".into(),
                "enabled".into(),
            ),
            (
                "/usr/lib/systemd/system/dbus.socket".into(),
                "static".into(),
            ),
            (
                "/usr/lib/systemd/system/getty@.service".into(),
                "enabled".into(),
            ),
        ];
        let units = vec![
            loaded("alpha.service", "Alpha", "active", "running"),
            loaded("only-loaded.service", "Nur geladen", "failed", "failed"),
            loaded("dbus.socket", "Socket", "active", "running"),
        ];
        let mut props = BTreeMap::new();
        props.insert("alpha.service".into(), (Some(42), Some(1024)));
        let list = merge_units(units, files, &props);
        let names: Vec<_> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["alpha.service", "only-loaded.service", "zeta.service"]
        );

        assert_eq!(list[0].description, "Alpha");
        assert_eq!(list[0].active_state, "active");
        assert_eq!(list[0].sub_state, "running");
        assert_eq!(list[0].unit_file_state, "enabled");
        assert_eq!(list[0].pid, Some(42));
        assert_eq!(list[0].mem_bytes, Some(1024));

        assert_eq!(list[2].active_state, "inactive");
        assert_eq!(list[2].sub_state, "dead");
        assert_eq!(list[2].unit_file_state, "disabled");
        assert_eq!(list[2].description, "zeta.service");
        assert_eq!(list[2].pid, None);
        assert_eq!(list[1].unit_file_state, "");
    }

    #[test]
    fn maps_dbus_errors() {
        assert_eq!(
            map_dbus_error("org.freedesktop.DBus.Error.AccessDenied", "nope"),
            ActionError::PermissionDenied
        );
        assert_eq!(
            map_dbus_error(
                "org.freedesktop.DBus.Error.InteractiveAuthorizationRequired",
                ""
            ),
            ActionError::PermissionDenied
        );
        assert_eq!(
            map_dbus_error(
                "org.freedesktop.systemd1.Error.AccessDenied",
                "Access denied"
            ),
            ActionError::PermissionDenied
        );
        assert_eq!(
            map_dbus_error(
                "org.freedesktop.systemd1.Error.NoSuchUnit",
                "Unit missing.service not loaded."
            ),
            ActionError::NotFound
        );
        assert!(matches!(
            map_dbus_error("org.freedesktop.systemd1.Error.JobFailed", "boom"),
            ActionError::Other(_)
        ));
        match map_dbus_error("org.freedesktop.DBus.Error.ServiceUnknown", "") {
            ActionError::Other(msg) => assert!(msg.contains("nicht erreichbar")),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn validates_unit_names() {
        for ok in [
            "ssh.service",
            "getty@tty1.service",
            "a:b_c.service",
            "x-y.service",
        ] {
            assert!(valid_unit_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".service",
            "ssh",
            "ssh.socket",
            "bad name.service",
            "../x.service",
            "a/b.service",
            "x;y.service",
        ] {
            assert!(!valid_unit_name(bad), "{bad}");
        }
        assert_eq!(
            check_name("ssh"),
            Err(ActionError::Other("invalid unit name".into()))
        );
    }

    #[test]
    fn matches_works_without_bus() {
        let svc = ServiceInfo {
            name: "demo.service".into(),
            description: "Demo".into(),
            active_state: "inactive".into(),
            sub_state: "dead".into(),
            unit_file_state: "disabled".into(),
            pid: None,
            mem_bytes: None,
        };
        assert!(svc.matches(ServiceFilter::Stopped));
        assert!(svc.matches(ServiceFilter::Disabled));
        assert!(!svc.matches(ServiceFilter::Running));
    }

    #[test]
    fn list_without_systemd_does_not_panic() {
        // Auf dieser Box gibt es keinen System-Bus und kein laufendes systemd.
        // Ist systemd doch erreichbar, muss die Liste sortiert sein.
        match list(ServiceScope::System) {
            Ok(list) => {
                let mut names: Vec<_> = list.iter().map(|s| s.name.clone()).collect();
                names.sort();
                let got: Vec<_> = list.iter().map(|s| s.name.clone()).collect();
                assert_eq!(got, names);
                assert!(list.iter().all(|s| s.name.ends_with(".service")));
            }
            Err(ActionError::Other(msg)) => assert!(!msg.is_empty()),
            Err(other) => panic!("unerwarteter Fehler: {other:?}"),
        }
        let _ = list(ServiceScope::User);
    }
}
