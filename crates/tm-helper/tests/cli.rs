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
    // PID 2 ist kthreadd und wird auch dann verweigert, wenn er nicht sichtbar ist.
    assert_eq!(code(&["kill", "2", "TERM"]), Some(4));
    assert_eq!(code(&["kill", "2", "KILL"]), Some(4));
}
