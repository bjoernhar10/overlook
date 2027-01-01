use std::process::Command;

fn code(args: &[&str]) -> Option<i32> {
    Command::new(env!("CARGO_BIN_EXE_tm-helper"))
        .args(args)
        .output()
        .unwrap()
        .status
        .code()
}

#[test]
fn argument_checks() {
    assert_eq!(code(&[]), Some(1));
    assert_eq!(code(&["kill", "123"]), Some(1));
    assert_eq!(code(&["kill", "123", "HUP"]), Some(1));
    assert_eq!(code(&["stop", "123", "TERM"]), Some(1));
    assert_eq!(code(&["kill", "abc", "TERM"]), Some(3));
    assert_eq!(code(&["kill", "-5", "TERM"]), Some(3));
    assert_eq!(code(&["kill", "1", "KILL"]), Some(4));
    assert_eq!(code(&["kill", "2147483647", "TERM"]), Some(5));
}

#[test]
fn terminates_child() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    assert_eq!(code(&["kill", &child.id().to_string(), "TERM"]), Some(0));
    assert!(!child.wait().unwrap().success());
}

#[test]
fn refuses_kthreadd() {
    // PID 2 is kthreadd and is refused even when not visible.
    assert_eq!(code(&["kill", "2", "TERM"]), Some(4));
    assert_eq!(code(&["kill", "2", "KILL"]), Some(4));
}

#[test]
fn read_procs_rejects_extra_arguments() {
    assert_eq!(code(&["read-procs", "/etc/passwd"]), Some(1));
    assert_eq!(code(&["read-procs", "--pid", "1"]), Some(1));
}

#[test]
fn read_procs_prints_snapshots_until_stdin_closes() {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_tm-helper"))
        .arg("read-procs")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    {
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(b"s\n").unwrap();
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert_eq!(text.lines().filter(|l| *l == "END").count(), 2);
    let me = std::process::id();
    assert!(text.lines().any(|l| l == format!("pid {me}")));
    // Only known record types are printed.
    assert!(text.lines().all(|l| {
        l == "END"
            || l == "fd"
            || l == "endfd"
            || l.starts_with("pid ")
            || l.starts_with("io ")
            || l.starts_with("drm-")
    }));
}

#[test]
fn renice_validation_and_child_process() {
    assert_eq!(code(&["renice", "abc", "5"]), Some(3));
    assert_eq!(code(&["renice", "-5", "5"]), Some(3));
    assert_eq!(code(&["renice", "100", "abc"]), Some(3));
    assert_eq!(code(&["renice", "100", "-21"]), Some(3));
    assert_eq!(code(&["renice", "100", "20"]), Some(3));
    assert_eq!(code(&["renice", "1", "5"]), Some(4));
    assert_eq!(code(&["renice", "2", "5"]), Some(4));
    assert_eq!(code(&["renice", "2147483647", "5"]), Some(5));

    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    assert_eq!(code(&["renice", &child.id().to_string(), "10"]), Some(0));
    let _ = child.kill();
    let _ = child.wait();
}
