use std::collections::HashSet;
use std::time::Duration;

use tm_core::*;

const FIXTURE: &str = include_str!("../fixtures/snapshot.json");

#[test]
fn fixture_matches_mock_snapshot() {
    let fixture: Snapshot = serde_json::from_str(FIXTURE).expect("fixture is not a valid Snapshot");
    let mock = mock_snapshot();
    assert_eq!(fixture, mock);
    assert_eq!(
        FIXTURE,
        serde_json::to_string_pretty(&mock).unwrap() + "\n",
        "Regenerate fixture: cargo run -q -p tm-cli -- --mock > crates/tm-core/fixtures/snapshot.json"
    );
}

#[test]
fn serde_roundtrip() {
    let snapshot = mock_snapshot();
    let json = serde_json::to_string(&snapshot).unwrap();
    let decoded: Snapshot = serde_json::from_str(&json).unwrap();
    assert_eq!(decoded, snapshot);

    for scope in [ServiceScope::System, ServiceScope::User] {
        let list = services::list_mock(scope).unwrap();
        let json = serde_json::to_string(&list).unwrap();
        let decoded: Vec<ServiceInfo> = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, list);
        let decoded_scope: ServiceScope =
            serde_json::from_str(&serde_json::to_string(&scope).unwrap()).unwrap();
        assert_eq!(decoded_scope, scope);
    }
}

#[test]
fn service_filters() {
    let filters = [
        ServiceFilter::Running,
        ServiceFilter::Failed,
        ServiceFilter::Stopped,
        ServiceFilter::Disabled,
    ];
    let service = |active: &str, sub: &str, file: &str| ServiceInfo {
        name: "test.service".into(),
        description: "Test".into(),
        active_state: active.into(),
        sub_state: sub.into(),
        unit_file_state: file.into(),
        pid: None,
        mem_bytes: None,
        kind: UnitKind::Service,
    };
    let cases = [
        (
            service("active", "running", "enabled"),
            [true, false, false, false],
        ),
        (
            service("failed", "failed", "enabled"),
            [false, true, false, false],
        ),
        (
            service("inactive", "dead", "enabled"),
            [false, false, true, false],
        ),
        (
            service("inactive", "dead", "disabled"),
            [false, false, true, true],
        ),
        (
            service("active", "running", "disabled"),
            [true, false, false, true],
        ),
        (
            service("active", "exited", "static"),
            [false, false, false, false],
        ),
        (
            service("activating", "start", "enabled"),
            [false, false, false, false],
        ),
    ];
    for (svc, expected) in cases {
        for (filter, want) in filters.iter().zip(expected) {
            assert_eq!(svc.matches(*filter), want, "{filter:?} for {svc:?}");
        }
    }
}

#[test]
fn mock_data_is_consistent() {
    let s = mock_snapshot();
    assert_eq!(s.cpu.per_core_pct.len(), usize::from(s.cpu.threads));
    assert_eq!(s.mem.used_bytes + s.mem.available_bytes, s.mem.total_bytes);

    let mut ids = vec![s.cpu.id.as_str(), s.mem.id.as_str()];
    ids.extend(s.disks.iter().map(|d| d.id.as_str()));
    ids.extend(s.nets.iter().map(|n| n.id.as_str()));
    ids.extend(s.gpus.iter().map(|g| g.id.as_str()));
    ids.extend(s.fans.iter().map(|f| f.id.as_str()));
    assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());

    let pids: HashSet<i32> = s.processes.iter().map(|p| p.pid).collect();
    assert_eq!(pids.len(), s.processes.len());
    for p in &s.processes {
        assert!(
            p.ppid == 0 || pids.contains(&p.ppid),
            "missing parent process for {}",
            p.pid
        );
    }
}

#[test]
fn sampler_delivers_varying_snapshots() {
    let rx = Sampler::spawn_mock(Duration::from_millis(5));
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(first.cpu, mock_snapshot().cpu);
    assert_ne!(first.cpu.per_core_pct, second.cpu.per_core_pct);
    assert_eq!(first.cpu.id, second.cpu.id);
    assert_eq!(first.fans[0].rpm, Some(0));
    assert_eq!(second.gpus[0].enc_pct, None);
}

#[test]
fn service_actions_reject_invalid_names() {
    let scope = ServiceScope::System;
    let invalid = Err(ActionError::Other("invalid unit name".into()));
    assert_eq!(services::start(scope, "ssh"), invalid);
    assert_eq!(services::stop(scope, "bad name.service"), invalid);
    assert_eq!(services::restart(scope, "../x.service"), invalid);
    assert_eq!(services::enable(scope, "x.target"), invalid);
}

#[test]
fn snapshot_json_helpers() {
    let snapshot = mock_snapshot();
    let json = snapshot.to_json_pretty().unwrap();
    assert_eq!(Snapshot::from_json(&json).unwrap(), snapshot);
    assert!(Snapshot::from_json("{}").is_err());
}

#[test]
fn real_sampler_starts_with_zero_rates() {
    let rx = Sampler::spawn(Duration::from_millis(20));
    let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(first.cpu.total_pct, None);
    assert!(first.cpu.per_core_pct.iter().all(|v| v.is_none()));
    assert!(first
        .disks
        .iter()
        .all(|d| d.read_bps.is_none() && d.write_bps.is_none()));
    assert!(first
        .nets
        .iter()
        .all(|n| n.rx_bps.is_none() && n.tx_bps.is_none()));
    let second = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(second.ts_ms >= first.ts_ms);
    assert!(!second.processes.is_empty());
    assert_ne!(second.processes, mock_snapshot().processes);
}

const UNITS_FIXTURE: &str = include_str!("../fixtures/units.json");

#[test]
fn units_fixture_matches_mock() {
    let mut all = Vec::new();
    for scope in [ServiceScope::System, ServiceScope::User] {
        let units = services::list_units_mock(
            scope,
            &[
                UnitKind::Service,
                UnitKind::Socket,
                UnitKind::Timer,
                UnitKind::Other,
            ],
        )
        .unwrap();
        assert!((1..=2).contains(&units.iter().filter(|u| u.kind == UnitKind::Socket).count()));
        assert!((1..=2).contains(&units.iter().filter(|u| u.kind == UnitKind::Timer).count()));
        for u in &units {
            assert_eq!(u.kind, UnitKind::from_name(&u.name));
            assert!(services::valid_unit_name(&u.name));
        }
        assert!(units.windows(2).all(|w| w[0].name < w[1].name));

        let mut only_services = services::list_mock(scope).unwrap();
        only_services.sort_by(|a, b| a.name.cmp(&b.name));
        assert!(only_services.iter().all(|s| s.kind == UnitKind::Service));
        assert_eq!(
            services::list_units_mock(scope, &[UnitKind::Service]).unwrap(),
            only_services
        );
        all.extend(units);
    }
    let fixture: Vec<ServiceInfo> = serde_json::from_str(UNITS_FIXTURE).unwrap();
    assert_eq!(fixture, all);
    assert_eq!(
        UNITS_FIXTURE,
        serde_json::to_string_pretty(&all).unwrap() + "\n"
    );
}

#[test]
fn service_info_without_kind_defaults_to_service() {
    let old = r#"{
        "name": "demo.service",
        "description": "Demo",
        "active_state": "active",
        "sub_state": "running",
        "unit_file_state": "enabled",
        "pid": 42,
        "mem_bytes": 1024
    }"#;
    let info: ServiceInfo = serde_json::from_str(old).unwrap();
    assert_eq!(info.kind, UnitKind::Service);
    assert_eq!(UnitKind::default(), UnitKind::Service);
}

#[test]
fn sampler_set_interval_clamps_wakes_and_records_history() {
    let (sampler, rx) = Sampler::start_mock(Duration::from_secs(5));
    assert_eq!(sampler.interval(), Duration::from_secs(5));

    // Receive initial sample immediately.
    let _first = rx.recv_timeout(Duration::from_secs(2)).unwrap();

    // Clamping bounds: < 250 ms clamps to 250 ms, > 10 s clamps to 10 s.
    sampler.set_interval(Duration::from_secs(30));
    assert_eq!(sampler.interval(), Sampler::MAX_INTERVAL);
    sampler.set_interval(Duration::from_millis(50));
    assert_eq!(sampler.interval(), Sampler::MIN_INTERVAL);

    // Waking from a long sleep (5 s / 10 s) down to 250 ms should deliver the
    // next sample well under 1.5 s.
    let started = std::time::Instant::now();
    let _second = rx.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "set_interval did not wake sleeping sampler promptly"
    );

    let m1 = sampler.history(HistoryWindow::M1);
    let m5 = sampler.history(HistoryWindow::M5);
    let m15 = sampler.history(HistoryWindow::M15);
    assert!(m1.len() >= 2);
    assert_eq!(m1.len(), m5.len());
    assert_eq!(m5.len(), m15.len());
}
