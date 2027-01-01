//! Privileged helper for Overlook.
//!
//! Usage:
//!   tm-helper kill <pid> <TERM|KILL>
//!   tm-helper renice <pid> <nice>
//!   tm-helper read-procs
//!
//! `read-procs` is read-only. It prints, for every process, the counters from
//! `/proc/<pid>/io` and the `drm-*` lines of its DRM file descriptors. It takes
//! no paths or other arguments. It writes one snapshot at start and then one
//! whenever a line arrives on stdin, and exits when stdin is closed.
//!
//! Exit codes:
//! - 0: success
//! - 1: invalid arguments
//! - 3: invalid PID or nice value
//! - 4: refused (PID <= 1, own process for kill, or kernel thread)
//! - 5: process not found
//! - 6: permission denied
//! - 7: other error while performing the action

use std::fs;
use std::io::{self, BufRead, Write};
use std::process::ExitCode;

use nix::errno::Errno;
use nix::sys::signal::{kill, Signal};
use nix::unistd::Pid;

const USAGE: &str = "\
Usage: tm-helper kill <pid> <TERM|KILL>
       tm-helper renice <pid> <nice>
       tm-helper read-procs";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.as_slice() == ["read-procs"] {
        return read_procs();
    }
    let [cmd, pid, arg] = args.as_slice() else {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    };
    match cmd.as_str() {
        "kill" => kill_cmd(pid, arg),
        "renice" => renice_cmd(pid, arg),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(1)
        }
    }
}

fn kill_cmd(pid: &str, sig: &str) -> ExitCode {
    let signal = match sig {
        "TERM" => Signal::SIGTERM,
        "KILL" => Signal::SIGKILL,
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(1);
        }
    };
    let Ok(pid) = pid.parse::<i32>() else {
        eprintln!("Invalid PID");
        return ExitCode::from(3);
    };
    if pid <= 0 {
        eprintln!("Invalid PID");
        return ExitCode::from(3);
    }
    if pid <= 1 || pid == std::process::id() as i32 {
        eprintln!("Refused");
        return ExitCode::from(4);
    }
    if is_kernel_thread(pid) {
        eprintln!("Refused");
        return ExitCode::from(4);
    }
    match kill(Pid::from_raw(pid), signal) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Errno::ESRCH) => {
            eprintln!("Process not found");
            ExitCode::from(5)
        }
        Err(Errno::EPERM) => {
            eprintln!("Permission denied");
            ExitCode::from(6)
        }
        Err(e) => {
            eprintln!("Sending the signal failed: {e}");
            ExitCode::from(7)
        }
    }
}

fn renice_cmd(pid_str: &str, nice_str: &str) -> ExitCode {
    let Ok(pid) = pid_str.parse::<i32>() else {
        eprintln!("Invalid PID");
        return ExitCode::from(3);
    };
    if pid <= 0 {
        eprintln!("Invalid PID");
        return ExitCode::from(3);
    }
    let Ok(nice) = nice_str.parse::<i32>() else {
        eprintln!("Invalid nice value");
        return ExitCode::from(3);
    };
    if !(-20..=19).contains(&nice) {
        eprintln!("Nice value out of range (-20..=19)");
        return ExitCode::from(3);
    }
    if pid <= 1 || is_kernel_thread(pid) {
        eprintln!("Refused");
        return ExitCode::from(4);
    }
    // SAFETY: setpriority is a standard POSIX syscall taking scalar arguments.
    let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid as libc::id_t, nice) };
    if rc == 0 {
        return ExitCode::SUCCESS;
    }
    match Errno::last() {
        Errno::ESRCH => {
            eprintln!("Process not found");
            ExitCode::from(5)
        }
        Errno::EPERM | Errno::EACCES => {
            eprintln!("Permission denied");
            ExitCode::from(6)
        }
        e => {
            eprintln!("Changing priority failed: {e}");
            ExitCode::from(7)
        }
    }
}

/// Writes one snapshot of all processes.
fn dump(out: &mut impl Write) -> io::Result<()> {
    let Ok(entries) = fs::read_dir("/proc") else {
        return Ok(());
    };
    let mut pids: Vec<u32> = entries
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
        .collect();
    pids.sort_unstable();
    for pid in pids {
        writeln!(out, "pid {pid}")?;
        if let Ok(text) = fs::read_to_string(format!("/proc/{pid}/io")) {
            let mut sum = 0u64;
            let mut found = false;
            for line in text.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k == "read_bytes" || k == "write_bytes" {
                        sum += v.trim().parse::<u64>().unwrap_or(0);
                        found = true;
                    }
                }
            }
            if found {
                writeln!(out, "io {sum}")?;
            }
        }
        let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fdinfo")) else {
            continue;
        };
        for fd in fds.flatten() {
            let Ok(text) = fs::read_to_string(fd.path()) else {
                continue;
            };
            if !text.lines().any(|l| l.starts_with("drm-driver:")) {
                continue;
            }
            writeln!(out, "fd")?;
            for line in text.lines().filter(|l| l.starts_with("drm-")) {
                writeln!(out, "{}", line.replace(['\r'], ""))?;
            }
            writeln!(out, "endfd")?;
        }
    }
    writeln!(out, "END")?;
    out.flush()
}

fn read_procs() -> ExitCode {
    let stdout = io::stdout();
    let mut out = stdout.lock();
    if dump(&mut out).is_err() {
        return ExitCode::SUCCESS;
    }
    let stdin = io::stdin();
    for line in stdin.lock().lines() {
        if line.is_err() {
            break;
        }
        if dump(&mut out).is_err() {
            break;
        }
    }
    ExitCode::SUCCESS
}

const PF_KTHREAD: u64 = 0x0020_0000;

/// kthreadd (PID 2), child of kthreadd (ppid 2), or PF_KTHREAD in /proc/<pid>/stat.
fn is_kernel_thread(pid: i32) -> bool {
    if pid == 2 {
        return true;
    }
    let Ok(text) = fs::read_to_string(format!("/proc/{pid}/stat")) else {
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
