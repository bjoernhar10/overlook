//! Privilegierter Helper für das Beenden fremder Prozesse.
//!
//! Aufruf: tm-helper kill <pid> <TERM|KILL>
//!
//! Exitcodes:
//! - 0: Signal gesendet
//! - 1: ungültige Argumente
//! - 3: ungültige PID (keine positive Zahl)
//! - 4: verweigert (PID <= 1 oder eigener Prozess)
//! - 5: Prozess nicht gefunden
//! - 6: keine Berechtigung
//! - 7: sonstiger Fehler beim Senden des Signals

use std::process::ExitCode;

use nix::errno::Errno;
use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;

const USAGE: &str = "Verwendung: tm-helper kill <pid> <TERM|KILL>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [cmd, pid, sig] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    };
    if cmd != "kill" {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    }
    let signal = match sig.as_str() {
        "TERM" => Signal::SIGTERM,
        "KILL" => Signal::SIGKILL,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(1);
        }
    };
    let Ok(pid) = pid.parse::<i32>() else {
        eprintln!("Ungültige PID");
        return ExitCode::from(3);
    };
    if pid <= 0 {
        eprintln!("Ungültige PID");
        return ExitCode::from(3);
    }
    if pid <= 1 || pid == std::process::id() as i32 {
        eprintln!("Verweigert");
        return ExitCode::from(4);
    }
    if is_kernel_thread(pid) {
        eprintln!("Verweigert");
        return ExitCode::from(4);
    }
    match kill(Pid::from_raw(pid), signal) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Errno::ESRCH) => {
            eprintln!("Prozess nicht gefunden");
            ExitCode::from(5)
        }
        Err(Errno::EPERM) => {
            eprintln!("Keine Berechtigung");
            ExitCode::from(6)
        }
        Err(e) => {
            eprintln!("Signal fehlgeschlagen: {e}");
            ExitCode::from(7)
        }
    }
}

const PF_KTHREAD: u64 = 0x0020_0000;

/// kthreadd (PID 2), Kind von kthreadd (ppid 2) oder PF_KTHREAD in /proc/<pid>/stat.
fn is_kernel_thread(pid: i32) -> bool {
    if pid == 2 {
        return true;
    }
    let Ok(text) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return false;
    };
    let Some(close) = text.rfind(')') else {
        return false;
    };
    let rest: Vec<&str> = text[close + 1..].split_whitespace().collect();
    let ppid = rest.get(1).and_then(|v| v.parse::<i32>().ok());
    let flags = rest.get(6).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    ppid == Some(2) || flags & PF_KTHREAD != 0
}
