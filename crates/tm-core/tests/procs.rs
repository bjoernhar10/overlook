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
        .all(|p| p.cpu_pct.is_none() && p.disk_bps.is_none()));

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
    let cpu = host.cpu_pct.expect("cpu after second tick");
    assert!((cpu - 10.0).abs() < 0.01, "{cpu}");
    assert!(host.disk_bps.is_some_and(|d| d > 0));
    let gpu = host.gpu_pct.expect("GPU-Auslastung nach zweitem Tick");
    assert!(gpu > 0.0 && gpu <= 100.0, "{gpu}");
    assert!(!second.processes.iter().any(|p| p.pid == 1100));
    let reused = second.processes.iter().find(|p| p.pid == 1200).unwrap();
    assert_eq!(reused.cpu_pct, None);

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
fn set_nice_lowers_priority_and_validates_inputs() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    let pid = child.id() as i32;

    // Lowering priority (higher nice value) on own process succeeds directly via setpriority.
    procs::set_nice(pid, 10).unwrap();
    let d = procs::details(pid).unwrap();
    assert_eq!(d.nice, 10);

    // Out-of-range nice values and protected PIDs are rejected.
    assert!(procs::set_nice(pid, -21).is_err());
    assert!(procs::set_nice(pid, 20).is_err());
    assert_eq!(
        procs::set_nice(1, 5),
        Err(ActionError::Other("refused".into()))
    );
    assert_eq!(
        procs::set_nice(2, 5),
        Err(ActionError::Other("refused".into()))
    );
    assert_eq!(procs::set_nice(i32::MAX, 5), Err(ActionError::NotFound));

    let _ = child.kill();
    let _ = child.wait();
}

#[test]
fn metadata_cache_invalidates_on_pid_reuse_with_new_starttime() {
    let root = std::env::temp_dir().join(format!("overlook-cache-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let pdir = root.join("proc/7001");
    fs::create_dir_all(&pdir).unwrap();
    fs::write(root.join("proc/stat"), "cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
    fs::write(
        root.join("proc/meminfo"),
        "MemTotal:       16384000 kB\nMemAvailable:   12000000 kB\n",
    )
    .unwrap();
    fs::write(
        pdir.join("stat"),
        "7001 (first-app) S 1 7001 7001 0 -1 4194304 0 0 0 0 10 5 0 0 20 0 1 0 100 0 100",
    )
    .unwrap();
    fs::write(
        pdir.join("status"),
        "Name:\tfirst-app\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t4096 kB\n",
    )
    .unwrap();
    fs::write(pdir.join("cmdline"), "/usr/bin/first-app\0--old\0").unwrap();
    fs::write(
        pdir.join("cgroup"),
        "0::/user.slice/app.slice/app-gnome-org.example.first-111.scope\n",
    )
    .unwrap();

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s1 = c.sample();
    let p1 = s1.processes.iter().find(|p| p.pid == 7001).unwrap();
    assert_eq!(p1.cmdline, "/usr/bin/first-app --old");
    assert_eq!(p1.app_id.as_deref(), Some("org.example.first"));

    // PID 7001 reused with a new starttime (200 instead of 100)
    fs::write(
        pdir.join("stat"),
        "7001 (second-app) S 1 7001 7001 0 -1 4194304 0 0 0 0 10 5 0 0 20 0 1 0 200 0 100",
    )
    .unwrap();
    fs::write(pdir.join("cmdline"), "/usr/bin/second-app\0--new\0").unwrap();
    fs::write(
        pdir.join("cgroup"),
        "0::/user.slice/app.slice/app-gnome-org.example.second-222.scope\n",
    )
    .unwrap();

    let s2 = c.sample();
    let p2 = s2.processes.iter().find(|p| p.pid == 7001).unwrap();
    assert_eq!(p2.cmdline, "/usr/bin/second-app --new");
    assert_eq!(p2.app_id.as_deref(), Some("org.example.second"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn drm_fast_path_reads_only_dev_dri_descriptors() {
    use std::os::unix::fs::symlink;

    let root = std::env::temp_dir().join(format!("overlook-dri-fd-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let pdir = root.join("proc/7002");
    fs::create_dir_all(pdir.join("fd")).unwrap();
    fs::create_dir_all(pdir.join("fdinfo")).unwrap();
    fs::write(root.join("proc/stat"), "cpu  100 0 50 850 0 0 0 0 0 0\n").unwrap();
    fs::write(
        root.join("proc/meminfo"),
        "MemTotal:       16384000 kB\nMemAvailable:   12000000 kB\n",
    )
    .unwrap();
    fs::write(
        pdir.join("stat"),
        "7002 (gpu-app) S 1 7002 7002 0 -1 4194304 0 0 0 0 10 5 0 0 20 0 1 0 100 0 100",
    )
    .unwrap();
    fs::write(
        pdir.join("status"),
        "Name:\tgpu-app\nUid:\t1000\t1000\t1000\t1000\nVmRSS:\t4096 kB\n",
    )
    .unwrap();

    // fd 0 is /dev/null (should be skipped even if fdinfo/0 had drm keys), fd 5 is /dev/dri/renderD128
    symlink("/dev/null", pdir.join("fd/0")).unwrap();
    fs::write(
        pdir.join("fdinfo/0"),
        "drm-driver:\tamdgpu\ndrm-client-id:\t99\ndrm-pdev:\t0000:03:00.0\ndrm-memory-vram:\t999999 KiB\n",
    )
    .unwrap();
    symlink("/dev/dri/renderD128", pdir.join("fd/5")).unwrap();
    fs::write(
        pdir.join("fdinfo/5"),
        "drm-driver:\tamdgpu\ndrm-client-id:\t1\ndrm-pdev:\t0000:03:00.0\ndrm-memory-vram:\t1024 KiB\n",
    )
    .unwrap();

    let mut c = Collector::with_root(SysRoot::from_root(&root));
    let s = c.sample();
    let p = s.processes.iter().find(|p| p.pid == 7002).unwrap();
    assert_eq!(p.gpu_mem_bytes, Some(1024 * 1024));

    let _ = fs::remove_dir_all(&root);
}
