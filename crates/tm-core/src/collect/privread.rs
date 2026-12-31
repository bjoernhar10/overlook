//! Opt-in privileged reads of other users' `/proc/<pid>/io` and DRM fdinfo
//! through `tm-helper read-procs` (pkexec + polkit).

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

use super::drm::{parse_helper_output, HelperClients};
use crate::error::ActionError;

#[derive(Default, Clone)]
pub(crate) struct PrivilegedData {
    pub clients: HelperClients,
    pub io: HashMap<i32, u64>,
}

struct Session {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<PrivilegedData>,
    latest: PrivilegedData,
}

static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();

fn slot() -> &'static Mutex<Option<Session>> {
    SESSION.get_or_init(|| Mutex::new(None))
}

/// Starts the helper via pkexec. Blocks until the password dialog is answered.
pub fn enable() -> Result<(), ActionError> {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        return Ok(());
    }
    let mut child = Command::new("pkexec")
        .arg(crate::api::procs::helper_path())
        .arg("read-procs")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ActionError::Other(format!("could not start pkexec: {e}")))?;
    let stdin = child.stdin.take().expect("stdin piped");
    let stdout = child.stdout.take().expect("stdout piped");
    let (tx, rx) = mpsc::channel();
    thread::Builder::new()
        .name("overlook-privread".into())
        .spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut frame = String::new();
            loop {
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                if line.trim_end() == "END" {
                    let (clients, io) = parse_helper_output(&frame);
                    if tx.send(PrivilegedData { clients, io }).is_err() {
                        break;
                    }
                    frame.clear();
                } else {
                    frame.push_str(&line);
                }
            }
        })
        .map_err(|e| ActionError::Other(format!("could not start reader thread: {e}")))?;

    // Wait for the first frame, which only arrives after successful authentication.
    let mut session = Session {
        child,
        stdin,
        rx,
        latest: PrivilegedData::default(),
    };
    match session.rx.recv_timeout(Duration::from_secs(120)) {
        Ok(first) => {
            session.latest = first;
            *guard = Some(session);
            Ok(())
        }
        Err(_) => {
            let _ = session.child.kill();
            let _ = session.child.wait();
            Err(ActionError::PermissionDenied)
        }
    }
}

/// Stops the helper.
pub fn disable() {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut s) = guard.take() {
        let _ = s.child.kill();
        let _ = s.child.wait();
    }
}

pub fn is_enabled() -> bool {
    slot().lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Latest data; asks the helper for a new snapshot for the next call.
pub(crate) fn snapshot() -> PrivilegedData {
    let mut guard = slot().lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else {
        return PrivilegedData::default();
    };
    while let Ok(d) = s.rx.try_recv() {
        s.latest = d;
    }
    if s.stdin
        .write_all(b"s\n")
        .and_then(|_| s.stdin.flush())
        .is_err()
    {
        // Helper exited.
        let _ = s.child.wait();
        *guard = None;
        return PrivilegedData::default();
    }
    guard.as_ref().map(|s| s.latest.clone()).unwrap_or_default()
}
