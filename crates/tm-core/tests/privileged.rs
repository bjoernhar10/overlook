//! Tests für privilegierte Aktionen mit einem pkexec-Ersatz.
//!
//! Eigene Test-Binary, und alle Fälle laufen in einem einzigen Test, damit
//! Änderungen an PATH und TM_HELPER_PATH keine anderen Tests beeinflussen.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use tm_core::{procs, ActionError};

#[test]
fn privileged_actions_map_pkexec_exit_codes_and_signals() {
    let dir = std::env::temp_dir().join(format!("tm-core-pkexec-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    // Ersatz für pkexec: protokolliert die Argumente und beendet sich mit dem
    // Exitcode aus der Datei "code".
    let script = dir.join("pkexec");
    fs::write(
        &script,
        "#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/args\"\nexit \"$(cat \"$(dirname \"$0\")/code\")\"\n",
    )
    .unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![dir.clone()];
    paths.extend(std::env::split_paths(&old_path));
    std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    std::env::set_var("TM_HELPER_PATH", "/opt/test/tm-helper");

    let args = || {
        fs::read_to_string(dir.join("args"))
            .unwrap()
            .trim()
            .to_string()
    };
    let set_code = |code: &str| fs::write(dir.join("code"), code).unwrap();
    // TM_HELPER_PATH gilt nur in Debug-/Test-Builds; im Release immer der Standardpfad.
    let helper = if cfg!(debug_assertions) {
        "/opt/test/tm-helper"
    } else {
        procs::DEFAULT_HELPER_PATH
    };

    set_code("0");
    assert_eq!(procs::kill_privileged(4242), Ok(()));
    assert_eq!(args(), format!("{helper} kill 4242 KILL"));
    assert_eq!(procs::terminate_privileged(4242), Ok(()));
    assert_eq!(args(), format!("{helper} kill 4242 TERM"));
    assert_eq!(
        procs::signal_privileged(4242, tm_core::KillSignal::Term),
        Ok(())
    );
    assert_eq!(args(), format!("{helper} kill 4242 TERM"));

    let run = |code: &str| {
        set_code(code);
        procs::kill_privileged(4242)
    };
    assert_eq!(run("126"), Err(ActionError::PermissionDenied));
    assert_eq!(run("127"), Err(ActionError::PermissionDenied));
    assert_eq!(run("6"), Err(ActionError::PermissionDenied));
    assert_eq!(run("5"), Err(ActionError::NotFound));
    assert_eq!(run("4"), Err(ActionError::Other("refused".into())));
    assert_eq!(
        procs::terminate_privileged(1),
        Err(ActionError::Other("refused".into()))
    );

    // Renice via pkexec + validation checks
    set_code("0");
    assert_eq!(procs::set_nice_privileged(4242, -5), Ok(()));
    assert_eq!(args(), format!("{helper} renice 4242 -5"));
    assert!(matches!(
        procs::set_nice_privileged(4242, -21),
        Err(ActionError::Other(_))
    ));
    assert!(matches!(
        procs::set_nice_privileged(4242, 20),
        Err(ActionError::Other(_))
    ));
    assert_eq!(
        procs::set_nice_privileged(1, 5),
        Err(ActionError::Other("refused".into()))
    );
    assert_eq!(
        procs::set_nice_privileged(2, 5),
        Err(ActionError::Other("refused".into()))
    );

    std::env::set_var("PATH", old_path);
    std::env::remove_var("TM_HELPER_PATH");
    fs::remove_dir_all(&dir).unwrap();
}

/// Sucht einen sichtbaren Kernel-Thread: PID 2 oder einen Prozess mit PF_KTHREAD.
fn find_kernel_thread() -> Option<i32> {
    for entry in fs::read_dir("/proc").ok()?.flatten() {
        let Ok(pid) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let Some(close) = stat.rfind(')') else {
            continue;
        };
        let rest: Vec<&str> = stat[close + 1..].split_whitespace().collect();
        let ppid = rest.get(1).and_then(|v| v.parse::<i32>().ok());
        let flags = rest.get(6).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        if pid == 2 || ppid == Some(2) || flags & 0x0020_0000 != 0 {
            return Some(pid);
        }
    }
    None
}

#[test]
fn kernel_threads_are_refused() {
    // kthreadd (PID 2) wird unabhängig davon verweigert, ob er sichtbar ist.
    let refused_kthreadd = Err(ActionError::Other("refused".into()));
    assert_eq!(procs::terminate(2), refused_kthreadd);
    assert_eq!(procs::kill(2), refused_kthreadd);
    let Some(pid) = find_kernel_thread() else {
        eprintln!("kein weiterer Kernel-Thread sichtbar");
        check_helper(2);
        return;
    };
    let refused = Err(ActionError::Other("refused".into()));
    assert_eq!(procs::terminate(pid), refused);
    assert_eq!(procs::kill(pid), refused);
    assert_eq!(procs::kill_privileged(pid), refused);
    assert_eq!(procs::terminate_privileged(pid), refused);

    check_helper(pid);
}

fn check_helper(pid: i32) {
    {
        let helper = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target")
            .join(if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            })
            .join("tm-helper");
        if helper.exists() {
            let out = Command::new(&helper)
                .args(["kill", &pid.to_string(), "TERM"])
                .output()
                .unwrap();
            assert_eq!(out.status.code(), Some(4));
        }
    }
}
