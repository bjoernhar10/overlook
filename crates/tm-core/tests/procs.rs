use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::Duration;

use tm_core::collect::procs::app_id_from_cgroup;
use tm_core::{procs, ActionError, Collector, ProcOptions, SysRoot};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sysroot/procs")
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&from).unwrap();
        if meta.file_type().is_symlink() {
            std::os::unix::fs::symlink(fs::read_link(&from).unwrap(), &to).unwrap();
        } else if meta.is_dir() {
            copy_dir(&from, &to);
        } else {
            fs::copy(&from, &to).unwrap();
        }
    }
}

fn copy_fixture(tag: &str) -> PathBuf {
    let dst = std::env::temp_dir().join(format!("tm-core-procs-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dst);
    copy_dir(&fixture(), &dst);
    dst
}

fn write(root: &Path, rel: &str, content: &str) {
    fs::write(root.join(rel), content).unwrap();
}

#[test]
fn app_id_parsing_and_escapes() {
    let cg = |unit: &str| format!("0::/user.slice/user-1000.slice/app.slice/{unit}\n");
    assert_eq!(
        app_id_from_cgroup(&cg("app-gnome-org.gnome.TextEditor-1234.scope")).as_deref(),
        Some("org.gnome.TextEditor")
    );
    assert_eq!(
        app_id_from_cgroup(&cg("app-KDE-org.kde.konsole-abc123.scope")).as_deref(),
        Some("org.kde.konsole")
    );
    assert_eq!(
        app_id_from_cgroup(&cg("app-flatpak-org.example.Flat-77.scope")).as_deref(),
        Some("org.example.Flat")
    );
    assert_eq!(
        app_id_from_cgroup(&cg("app-gnome-org.example.My\\x2dApp-99.scope")).as_deref(),
        Some("org.example.My-App")
    );
    assert_eq!(
        app_id_from_cgroup("0::/user.slice/snap.notes.notes.4f1c.scope\n").as_deref(),
        Some("snap.notes.notes")
    );
    assert_eq!(
        app_id_from_cgroup("0::/user.slice/user-1000.slice/session-3.scope\n"),
        None
    );
    // cgroup v1
    assert_eq!(
        app_id_from_cgroup("1:name=systemd:/user.slice/app-gnome-firefox-12.scope\n").as_deref(),
        Some("firefox")
    );
}

#[test]
fn processes_from_fixture() {
    let root = copy_fixture("basic");
    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let first = c.sample();
    let pids: Vec<i32> = first.processes.iter().map(|p| p.pid).collect();
    // kthreadd und kworker sind Kernel-Threads und standardmäßig ausgefiltert.
    assert_eq!(pids, [1, 900, 1000, 1001, 1002, 1100, 1200, 1300, 1400]);
    assert!(first
        .processes
        .iter()
        .all(|p| p.cpu_pct == 0.0 && p.disk_bps == 0));

    let get = |pid: i32| {
        first
            .processes
            .iter()
            .find(|p| p.pid == pid)
            .unwrap()
            .clone()
    };
    let host = get(1000);
    assert_eq!(host.name, "app-host");
    assert_eq!(host.ppid, 900);
    assert_eq!(host.cmdline, "/usr/bin/host");
    assert_eq!(host.user.as_deref(), Some("alice"));
    assert_eq!(host.mem_bytes, 50_000 * 1024);
    assert_eq!(host.swap_bytes, 2048 * 1024);
    assert_eq!(host.app_id.as_deref(), Some("org.example.Editor"));
    assert_eq!(get(1).user.as_deref(), Some("root"));
    // Ohne VmRSS: Summe aus RssAnon, RssFile, RssShmem.
    assert_eq!(get(1002).mem_bytes, 300 * 1024);
    assert_eq!(get(1002).swap_bytes, 0);
    // Kind ohne eigene app-Scope erbt vom Elternprozess.
    assert_eq!(get(1002).app_id.as_deref(), Some("org.example.Editor"));
    assert_eq!(get(1100).app_id.as_deref(), Some("org.example.Flat"));
    assert_eq!(get(1200).app_id.as_deref(), Some("snap.notes.notes"));
    assert_eq!(get(1300).app_id.as_deref(), Some("org.example.My-App"));
    // Nicht über systemd --user hinweg.
    assert_eq!(get(1400).app_id, None);
    assert_eq!(get(900).app_id, None);

    // Erste GPU-Messung: Speicher ja, Auslastung noch nicht.
    assert_eq!(host.gpu_pct, None);
    // Clients 7 und 8, fd 4 ist ein Duplikat von Client 7.
    assert_eq!(host.gpu_mem_bytes, Some(100 * 1024 * 1024));
    assert_eq!(get(1100).gpu_pct, None);
    assert_eq!(get(1100).gpu_mem_bytes, None);

    thread::sleep(Duration::from_millis(100));
    // Gesamt-CPU +1000 Ticks; PID 1000 +100 Ticks -> 10 %.
    write(&root, "proc/stat", "cpu  1500 0 700 8300 500 0 0 0 0 0\n");
    write(
        &root,
        "proc/1000/stat",
        "1000 (app-host) S 900 1000 1000 0 -1 4194304 0 0 0 0 180 70 0 0 20 0 1 0 60 0 0\n",
    );
    write(
        &root,
        "proc/1000/io",
        "read_bytes: 3000\nwrite_bytes: 1500\n",
    );
    // +0,5 s GPU-Zeit in render von Client 7.
    for fd in ["3", "4"] {
        let text = fs::read_to_string(root.join(format!("proc/1000/fdinfo/{fd}"))).unwrap();
        write(
            &root,
            &format!("proc/1000/fdinfo/{fd}"),
            &text.replace(
                "drm-engine-render:\t1000000000",
                "drm-engine-render:\t1500000000",
            ),
        );
    }
    // PID 1100 verschwindet, PID 1200 wird durch einen neuen Prozess mit gleicher PID ersetzt.
    fs::remove_dir_all(root.join("proc/1100")).unwrap();
    write(
        &root,
        "proc/1200/stat",
        "1200 (snap-app) S 900 1200 1200 0 -1 4194304 0 0 0 0 900 900 0 0 20 0 1 0 999 0 0\n",
    );

    let second = c.sample();
    let host = second.processes.iter().find(|p| p.pid == 1000).unwrap();
    assert!((host.cpu_pct - 10.0).abs() < 0.01, "{}", host.cpu_pct);
    assert!(host.disk_bps > 0);
    let gpu = host.gpu_pct.expect("GPU-Auslastung nach zweitem Tick");
    assert!(gpu > 0.0 && gpu <= 100.0, "{gpu}");
    assert!(!second.processes.iter().any(|p| p.pid == 1100));
    let reused = second.processes.iter().find(|p| p.pid == 1200).unwrap();
    assert_eq!(reused.cpu_pct, 0.0);

    // xe ohne sysfs-Auslastung: Fallback aus fdinfo.
    let gpu = &second.gpus[0];
    assert_eq!(gpu.id, "gpu:0000:03:00.0");
    assert!(gpu.util_pct.is_some());
    assert_eq!(gpu.vram_used_bytes, Some(100 * 1024 * 1024));

    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn kernel_threads_can_be_included() {
    let mut c = Collector::with_root(SysRoot::from_root(fixture()));
    c.set_proc_options(ProcOptions {
        include_kernel_threads: true,
    });
    let s = c.sample();
    assert!(s.processes.iter().any(|p| p.pid == 2));
    assert!(s.processes.iter().any(|p| p.pid == 15));
}

#[test]
fn missing_proc_yields_no_processes() {
    let mut c = Collector::with_root(SysRoot::from_root(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sysroot/empty"),
    ));
    assert!(c.sample().processes.is_empty());
}

#[test]
fn terminate_child_process() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let pid = child.id() as i32;
    procs::terminate(pid).unwrap();
    let status = child.wait().unwrap();
    assert!(!status.success());
    // Danach existiert der Prozess nicht mehr (Zombie wurde eingesammelt).
    assert_eq!(procs::kill(pid), Err(ActionError::NotFound));
}

#[test]
fn kill_child_process() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    procs::kill(child.id() as i32).unwrap();
    assert!(!child.wait().unwrap().success());
}

#[test]
fn action_errors() {
    assert_eq!(
        procs::terminate(1),
        Err(ActionError::Other("refused".into()))
    );
    assert_eq!(procs::kill(0), Err(ActionError::Other("refused".into())));
    assert_eq!(
        procs::kill(std::process::id() as i32),
        Err(ActionError::Other("refused".into()))
    );
    assert_eq!(
        procs::kill_privileged(1),
        Err(ActionError::Other("refused".into()))
    );
    // Nicht existierende PID: größer als jede mögliche PID.
    assert_eq!(procs::terminate(i32::MAX), Err(ActionError::NotFound));
}

#[test]
fn privileged_kill_maps_pkexec_exit_codes() {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let old_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![dir.clone()];
    paths.extend(std::env::split_paths(&old_path));
    std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
    std::env::set_var("TM_HELPER_PATH", "/opt/test/tm-helper");

    let run = |code: &str| {
        fs::write(dir.join("code"), code).unwrap();
        procs::kill_privileged(4242)
    };
    assert_eq!(run("0"), Ok(()));
    assert_eq!(
        fs::read_to_string(dir.join("args")).unwrap().trim(),
        "/opt/test/tm-helper kill 4242 KILL"
    );
    assert_eq!(run("126"), Err(ActionError::PermissionDenied));
    assert_eq!(run("127"), Err(ActionError::PermissionDenied));
    assert_eq!(run("5"), Err(ActionError::NotFound));
    assert_eq!(run("4"), Err(ActionError::Other("refused".into())));

    std::env::set_var("PATH", old_path);
    std::env::remove_var("TM_HELPER_PATH");
    fs::remove_dir_all(&dir).unwrap();
}
