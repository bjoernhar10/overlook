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
use crate::model::{ServiceInfo, ServiceScope, UnitKind};

const SYSTEMD: &str = "org.freedesktop.systemd1";
const MANAGER_PATH: &str = "/org/freedesktop/systemd1";
const MANAGER_IFACE: &str = "org.freedesktop.systemd1.Manager";
const SERVICE_IFACE: &str = "org.freedesktop.systemd1.Service";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const JOB_TIMEOUT: Duration = Duration::from_secs(10);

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

/// Prüft einen Unit-Namen: nur Zeichen aus A-Za-z0-9:_.@- und Endung
/// .service, .socket oder .timer.
pub fn valid_unit_name(name: &str) -> bool {
    [".service", ".socket", ".timer"]
        .iter()
        .any(|suffix| name.len() > suffix.len() && name.ends_with(suffix))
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
        return ActionError::BusUnavailable(format!(
            "systemd cannot be reached over D-Bus ({name})"
        ));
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
                ActionError::BusUnavailable(format!("systemd cannot be reached over D-Bus: {err}"))
            }
            other => map_dbus_error("", &other.to_string()),
        },
        zbus::Error::Connection(_, _) | zbus::Error::InputOutput(_) | zbus::Error::Address(_) => {
            ActionError::BusUnavailable(format!("cannot connect: {err}"))
        }
        zbus::Error::Failure(msg)
            if msg.contains("exited with status") || msg.contains("activat") =>
        {
            ActionError::BusUnavailable(format!("systemd cannot be reached over D-Bus: {msg}"))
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
        None => Err(ActionError::BusUnavailable(
            "timed out while connecting".into(),
        )),
    }
}

async fn manager(conn: &Connection) -> Result<zbus::Proxy<'static>, ActionError> {
    zbus::Proxy::new_owned(conn.clone(), SYSTEMD, MANAGER_PATH, MANAGER_IFACE)
        .await
        .map_err(map_zbus_error)
}

/// Liefert den Typ bekannter systemd-Units. Unbekannte Namen werden nicht gelistet.
fn known_kind(name: &str) -> Option<UnitKind> {
    let (base, suffix) = name.rsplit_once('.')?;
    if base.is_empty() {
        return None;
    }
    match suffix {
        "service" => Some(UnitKind::Service),
        "socket" => Some(UnitKind::Socket),
        "timer" => Some(UnitKind::Timer),
        "target" | "device" | "mount" | "automount" | "swap" | "path" | "slice" | "scope" => {
            Some(UnitKind::Other)
        }
        _ => None,
    }
}

fn selected(name: &str, kinds: &[UnitKind]) -> bool {
    known_kind(name).is_some_and(|k| kinds.contains(&k))
}

/// Führt ListUnits und ListUnitFiles zusammen. Auch nicht geladene Units erscheinen.
pub(crate) fn merge_units(
    loaded: Vec<LoadedUnit>,
    files: Vec<(String, String)>,
    props: &BTreeMap<String, (Option<i32>, Option<u64>)>,
    kinds: &[UnitKind],
) -> Vec<ServiceInfo> {
    let mut map: BTreeMap<String, ServiceInfo> = BTreeMap::new();
    for (path, state) in files {
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        if !selected(&name, kinds) {
            continue;
        }
        // Vorlagen ohne Instanz (z. B. getty@.service) sind nicht direkt startbar.
        if name
            .rsplit_once('.')
            .is_some_and(|(base, _)| base.ends_with('@'))
        {
            continue;
        }
        map.insert(
            name.clone(),
            ServiceInfo {
                description: name.clone(),
                kind: UnitKind::from_name(&name),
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
        if !selected(&u.name, kinds) {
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
            kind: UnitKind::from_name(&u.name),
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

async fn list_async(
    scope: ServiceScope,
    kinds: &[UnitKind],
) -> Result<Vec<ServiceInfo>, ActionError> {
    if kinds.is_empty() {
        return Ok(Vec::new());
    }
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
    Ok(merge_units(loaded, files, &props, kinds))
}

/// Ordnet das Ergebnis aus dem Signal JobRemoved einem Aktionsergebnis zu.
fn map_job_result(result: &str) -> Result<(), ActionError> {
    match result {
        // skipped: systemd hat den Job übersprungen, z. B. weil eine Bedingung
        // der Unit nicht erfüllt war. Das ist kein Fehler.
        "done" | "skipped" => Ok(()),
        "failed" | "dependency" | "timeout" | "canceled" => Err(ActionError::JobFailed {
            result: result.to_string(),
        }),
        other => Err(ActionError::Other(format!(
            "Unknown result of the systemd job: {other}"
        ))),
    }
}

/// Wartet auf das Ergebnis eines bestimmten Jobs. Signale anderer Jobs werden ignoriert.
async fn wait_for_job(
    signals: &mut zbus::proxy::SignalStream<'_>,
    job: &OwnedObjectPath,
    timeout: Duration,
) -> Result<(), ActionError> {
    use futures_core::Stream;

    // "/" bedeutet, dass kein Job eingereiht wurde.
    if job.as_str() == "/" {
        return Ok(());
    }
    let wait = async {
        loop {
            let next = std::future::poll_fn(|cx| Pin::new(&mut *signals).poll_next(cx)).await;
            let Some(msg) = next else {
                return Err(ActionError::Other(
                    "Connection to systemd closed while waiting for the job".into(),
                ));
            };
            let (_id, path, _unit, result): (u32, OwnedObjectPath, String, String) =
                msg.body().deserialize().map_err(map_zbus_error)?;
            if &path == job {
                return map_job_result(&result);
            }
        }
    };
    match with_timeout(wait, timeout).await {
        Some(result) => result,
        // Der Job läuft noch; systemd führt ihn weiter aus.
        None => Ok(()),
    }
}

async fn unit_action(scope: ServiceScope, name: &str, method: &str) -> Result<(), ActionError> {
    check_name(name)?;
    let conn = connect(scope).await?;
    let mgr = manager(&conn).await?;
    unit_action_on(&mgr, name, method, JOB_TIMEOUT).await
}

async fn unit_action_on(
    mgr: &zbus::Proxy<'_>,
    name: &str,
    method: &str,
    timeout: Duration,
) -> Result<(), ActionError> {
    // Vor dem Einreihen abonnieren, damit auch sehr kurze Jobs nicht verloren gehen.
    let subscribe = async {
        mgr.call::<_, _, ()>("Subscribe", &()).await?;
        mgr.receive_signal("JobRemoved").await
    };
    let mut signals = match with_timeout(subscribe, CONNECT_TIMEOUT).await {
        Some(Ok(s)) => s,
        Some(Err(e)) => return Err(map_zbus_error(e)),
        None => {
            return Err(ActionError::Other(
                "Timed out while subscribing to systemd signals".into(),
            ))
        }
    };
    let body = (name, "replace");
    // Dieser Aufruf kann einen polkit-Dialog enthalten; die Wartezeit dafür
    // zählt nicht zum anschließenden Timeout des Jobs.
    let call = mgr.call_with_flags::<_, _, OwnedObjectPath>(
        method,
        MethodFlags::ALLOW_INTERACTIVE_AUTH,
        &body,
    );
    let job = match with_timeout(call, CALL_TIMEOUT).await {
        Some(Ok(Some(job))) => job,
        Some(Ok(None)) => return Err(ActionError::Other("systemd did not return a job".into())),
        Some(Err(e)) => return Err(map_zbus_error(e)),
        None => return Err(ActionError::Other("Timed out during systemd call".into())),
    };
    wait_for_job(&mut signals, &job, timeout).await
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
        None => return Err(ActionError::Other("Timed out during systemd call".into())),
    }
    let reload = mgr.call_with_flags::<_, _, ()>("Reload", flags, &());
    match with_timeout(reload, CALL_TIMEOUT).await {
        Some(Ok(_)) => Ok(()),
        Some(Err(e)) => Err(map_zbus_error(e)),
        None => Err(ActionError::Other("Timed out during systemd call".into())),
    }
}

/// Liefert alle Dienste (.service) des gewählten Bereichs von systemd über D-Bus.
///
/// Ist kein Bus oder kein systemd erreichbar, wird ein Fehler geliefert, kein Panic.
pub fn list(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ActionError> {
    list_units(scope, &[UnitKind::Service])
}

/// Liefert die Units der angegebenen Typen, sortiert nach Name.
/// Eine leere Auswahl liefert eine leere Liste.
/// [UnitKind::Other] umfasst die übrigen systemd-Unit-Typen, z. B. target oder mount.
pub fn list_units(
    scope: ServiceScope,
    kinds: &[UnitKind],
) -> Result<Vec<ServiceInfo>, ActionError> {
    async_io::block_on(list_async(scope, kinds))
}

/// Beispieldienste (.service) für Entwicklung und Tests ohne systemd.
pub fn list_mock(scope: ServiceScope) -> Result<Vec<ServiceInfo>, ActionError> {
    Ok(mock_services(scope))
}

/// Beispiel-Units der angegebenen Typen, sortiert nach Name.
pub fn list_units_mock(
    scope: ServiceScope,
    kinds: &[UnitKind],
) -> Result<Vec<ServiceInfo>, ActionError> {
    let mut units = crate::mock::mock_units(scope);
    units.retain(|u| kinds.contains(&u.kind));
    Ok(units)
}

/// Startet eine Unit, z. B. NetworkManager.service.
///
/// Wartet nach dem Einreihen bis zu 10 Sekunden auf das Ergebnis des systemd-Jobs.
/// Die Zeit für eine polkit-Authentifizierung gehört zum Methodenaufruf und zählt
/// nicht zu diesen 10 Sekunden.
/// Ist der Job fehlgeschlagen, abgebrochen oder wegen einer Abhängigkeit beendet,
/// wird [ActionError::JobFailed] geliefert.
/// Läuft der Job nach 10 Sekunden noch, wird trotzdem Ok geliefert; der Job wird
/// dabei nicht abgebrochen.
pub fn start(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_action(scope, name, "StartUnit"))
}

/// Stoppt eine Unit.
///
/// Wartet bis zu 10 Sekunden auf das Job-Ergebnis, siehe [start].
pub fn stop(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_action(scope, name, "StopUnit"))
}

/// Startet eine Unit neu.
///
/// Wartet bis zu 10 Sekunden auf das Job-Ergebnis, siehe [start].
pub fn restart(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_action(scope, name, "RestartUnit"))
}

/// Aktiviert eine Unit (EnableUnitFiles) und lädt systemd neu.
///
/// EnableUnitFiles und Reload arbeiten synchron und erzeugen keinen Job.
/// Die Unit wird dadurch weder gestartet noch gestoppt.
pub fn enable(scope: ServiceScope, name: &str) -> Result<(), ActionError> {
    async_io::block_on(unit_files_action(scope, name, "EnableUnitFiles"))
}

/// Deaktiviert eine Unit (DisableUnitFiles) und lädt systemd neu.
///
/// Arbeitet synchron ohne Job, siehe [enable].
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
        let list = merge_units(units, files, &props, &[UnitKind::Service]);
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
    fn merge_filters_requested_unit_kinds() {
        let units = vec![
            loaded("demo.service", "Demo", "active", "running"),
            loaded("demo.socket", "Socket", "active", "listening"),
            loaded("multi-user.target", "Target", "active", "active"),
        ];
        let files = vec![
            ("/etc/systemd/system/backup.timer".into(), "disabled".into()),
            (
                "/etc/systemd/system/template@.timer".into(),
                "static".into(),
            ),
            ("/etc/systemd/system/README".into(), String::new()),
        ];
        let props = BTreeMap::new();
        let list = merge_units(
            units.clone(),
            files.clone(),
            &props,
            &[UnitKind::Socket, UnitKind::Timer],
        );
        let got: Vec<_> = list.iter().map(|s| (s.name.as_str(), s.kind)).collect();
        assert_eq!(
            got,
            [
                ("backup.timer", UnitKind::Timer),
                ("demo.socket", UnitKind::Socket)
            ]
        );
        assert_eq!(list[0].active_state, "inactive");
        assert_eq!(list[0].sub_state, "dead");

        let other = merge_units(units.clone(), files.clone(), &props, &[UnitKind::Other]);
        assert_eq!(other.len(), 1);
        assert_eq!(other[0].name, "multi-user.target");
        assert!(merge_units(units, files, &props, &[]).is_empty());
        assert_eq!(list_units(ServiceScope::System, &[]), Ok(Vec::new()));
    }

    #[test]
    fn maps_job_results() {
        assert_eq!(map_job_result("done"), Ok(()));
        assert_eq!(map_job_result("skipped"), Ok(()));
        for result in ["failed", "dependency", "timeout", "canceled"] {
            assert_eq!(
                map_job_result(result),
                Err(ActionError::JobFailed {
                    result: result.into()
                })
            );
        }
        assert!(matches!(
            map_job_result("unexpected"),
            Err(ActionError::Other(_))
        ));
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
        for name in [
            "org.freedesktop.DBus.Error.ServiceUnknown",
            "org.freedesktop.DBus.Error.NameHasNoOwner",
            "org.freedesktop.DBus.Error.NoServer",
        ] {
            let err = map_dbus_error(name, "");
            assert!(matches!(err, ActionError::BusUnavailable(_)), "{err:?}");
            assert!(err.to_string().contains("D-Bus"), "{err}");
        }
        assert!(
            ActionError::BusUnavailable("timed out while connecting".into())
                .to_string()
                .contains("D-Bus")
        );
    }

    #[test]
    fn validates_unit_names() {
        for ok in [
            "ssh.service",
            "dbus.socket",
            "fstrim.timer",
            "getty@tty1.service",
            "a:b_c.service",
            "x-y.service",
        ] {
            assert!(valid_unit_name(ok), "{ok}");
        }
        for bad in [
            "",
            ".service",
            ".socket",
            ".timer",
            "ssh",
            "multi-user.target",
            "bad name.socket",
            "../x.timer",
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
            kind: UnitKind::Service,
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
            Err(ActionError::BusUnavailable(msg)) => assert!(!msg.is_empty()),
            Err(other) => panic!("unexpected error: {other:?}"),
        }
        let _ = list(ServiceScope::User);
    }

    struct PrivateBus(std::process::Child);

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    struct FakeSystemd {
        subscribed: bool,
        next_id: u32,
    }

    impl FakeSystemd {
        async fn enqueue(
            &mut self,
            unit: String,
            mode: String,
            emitter: zbus::object_server::SignalEmitter<'_>,
        ) -> OwnedObjectPath {
            assert_eq!(mode, "replace");
            self.next_id += 2;
            let id = self.next_id;
            let job =
                OwnedObjectPath::try_from(format!("/org/freedesktop/systemd1/job/{id}")).unwrap();
            let other =
                OwnedObjectPath::try_from(format!("/org/freedesktop/systemd1/job/{}", id + 1))
                    .unwrap();
            if !self.subscribed {
                return job;
            }
            // Ein fremder Job darf das eigene Ergebnis nicht beeinflussen.
            Self::job_removed(
                &emitter,
                id + 1,
                other,
                "other.service".into(),
                "canceled".into(),
            )
            .await
            .unwrap();
            let result = unit.split('.').next().unwrap_or("");
            if result == "slow" {
                // Simuliert einen länger offenen Authentifizierungsdialog.
                async_io::Timer::after(Duration::from_millis(350)).await;
                Self::job_removed(&emitter, id, job.clone(), unit, "done".into())
                    .await
                    .unwrap();
            } else if result != "pending" {
                // Signal vor der Antwort auf den Methodenaufruf.
                Self::job_removed(&emitter, id, job.clone(), unit.clone(), result.into())
                    .await
                    .unwrap();
            }
            job
        }
    }

    #[zbus::interface(name = "org.freedesktop.systemd1.Manager")]
    impl FakeSystemd {
        fn subscribe(&mut self) {
            self.subscribed = true;
        }

        async fn start_unit(
            &mut self,
            unit: String,
            mode: String,
            #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        ) -> OwnedObjectPath {
            self.enqueue(unit, mode, emitter).await
        }

        async fn stop_unit(
            &mut self,
            unit: String,
            mode: String,
            #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        ) -> OwnedObjectPath {
            self.enqueue(unit, mode, emitter).await
        }

        async fn restart_unit(
            &mut self,
            unit: String,
            mode: String,
            #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        ) -> OwnedObjectPath {
            self.enqueue(unit, mode, emitter).await
        }

        #[zbus(signal)]
        async fn job_removed(
            emitter: &zbus::object_server::SignalEmitter<'_>,
            id: u32,
            job: OwnedObjectPath,
            unit: String,
            result: String,
        ) -> zbus::Result<()>;
    }

    #[test]
    fn waits_for_matching_job_on_private_bus() {
        use std::io::{BufRead, BufReader};
        use std::process::{Command, Stdio};

        let child = match Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                eprintln!("dbus-daemon not available, skipping test");
                return;
            }
            Err(e) => panic!("dbus-daemon: {e}"),
        };
        let mut bus = PrivateBus(child);
        let mut address = String::new();
        BufReader::new(bus.0.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        let address = address.trim();
        assert!(!address.is_empty());

        async_io::block_on(async {
            let _server = zbus::connection::Builder::address(address)
                .name(SYSTEMD)
                .serve_at(
                    MANAGER_PATH,
                    FakeSystemd {
                        subscribed: false,
                        next_id: 0,
                    },
                )
                .build()
                .await
                .unwrap();
            let client = zbus::connection::Builder::address(address)
                .build()
                .await
                .unwrap();
            let mgr = manager(&client).await.unwrap();
            let t = Duration::from_secs(3);

            assert_eq!(
                unit_action_on(&mgr, "done.service", "StartUnit", t).await,
                Ok(())
            );
            for (unit, method, result) in [
                ("failed.service", "StopUnit", "failed"),
                ("dependency.service", "RestartUnit", "dependency"),
                ("timeout.service", "StartUnit", "timeout"),
                ("canceled.service", "StopUnit", "canceled"),
            ] {
                assert_eq!(
                    unit_action_on(&mgr, unit, method, t).await,
                    Err(ActionError::JobFailed {
                        result: result.into()
                    })
                );
            }
            assert_eq!(
                unit_action_on(
                    &mgr,
                    "slow.service",
                    "StartUnit",
                    Duration::from_millis(200)
                )
                .await,
                Ok(())
            );
            let started = std::time::Instant::now();
            assert_eq!(
                unit_action_on(
                    &mgr,
                    "pending.service",
                    "StartUnit",
                    Duration::from_millis(100)
                )
                .await,
                Ok(())
            );
            assert!(started.elapsed() >= Duration::from_millis(100));
            assert!(started.elapsed() < Duration::from_secs(3));
        });
    }
}
