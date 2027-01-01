//! Flatpak sandbox detection and host-side gatherer protocol.
//!
//! Inside a Flatpak sandbox, `/proc` only shows processes inside the sandbox's
//! own PID namespace. To monitor the host system, Overlook detects the sandbox
//! via `FLATPAK_ID` or `/.flatpak-info` and spawns a bundled host-side gatherer
//! (`overlook-cli gather --stream`) through `flatpak-spawn --host`, streaming
//! newline-delimited JSON [Snapshot] objects back over stdout.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use crate::model::Snapshot;

/// Returns `true` if the current process is running inside a Flatpak sandbox.
pub fn is_flatpak() -> bool {
    std::env::var_os("FLATPAK_ID").is_some() || Path::new("/.flatpak-info").is_file()
}

/// Parses the `app-path=` entry under `[Instance]` from a `/.flatpak-info` file.
pub(crate) fn parse_flatpak_info_app_path(text: &str) -> Option<PathBuf> {
    let mut in_instance = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_instance = line == "[Instance]";
            continue;
        }
        if !in_instance {
            continue;
        }
        if let Some(val) = line.strip_prefix("app-path=") {
            let val = val.trim();
            if !val.is_empty() {
                return Some(PathBuf::from(val));
            }
        }
    }
    None
}

/// Resolves the host-visible app files directory from `/.flatpak-info`.
pub fn flatpak_app_path() -> Option<PathBuf> {
    let text = fs::read_to_string("/.flatpak-info").ok()?;
    parse_flatpak_info_app_path(&text)
}

/// Resolves the host-side gatherer executable path.
///
/// Order:
/// 1. `OVERLOOK_GATHERER_PATH` environment override (for development/tests).
/// 2. `<app-path>/bin/overlook-cli` from `/.flatpak-info`.
/// 3. `overlook-cli` on the host `PATH`.
pub fn gatherer_binary_path() -> PathBuf {
    if let Some(p) = std::env::var_os("OVERLOOK_GATHERER_PATH").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    if let Some(app_path) = flatpak_app_path() {
        return app_path.join("bin/overlook-cli");
    }
    PathBuf::from("overlook-cli")
}

/// Builds the `flatpak-spawn --host ...` command to run the host gatherer.
pub fn host_gatherer_command(interval: Duration) -> Command {
    let bin = gatherer_binary_path();
    let ms = interval.as_millis().max(250);
    let mut cmd = Command::new("flatpak-spawn");
    cmd.args(["--host"])
        .arg(bin)
        .args(["gather", "--stream", "--interval-ms", &ms.to_string()]);
    cmd
}

/// Running host-side gatherer child process emitting NDJSON [Snapshot] lines.
pub struct GathererClient {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    line: String,
}

impl GathererClient {
    /// Spawns a gatherer from an arbitrary [Command] (used by Flatpak mode and tests).
    pub fn spawn_command(mut cmd: Command) -> std::io::Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("gatherer stdout not piped"))?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
            line: String::with_capacity(64 * 1024),
        })
    }

    /// Spawns the host gatherer via `flatpak-spawn --host`.
    pub fn spawn_host(interval: Duration) -> std::io::Result<Self> {
        Self::spawn_command(host_gatherer_command(interval))
    }

    /// Sends a runtime interval update (`interval <ms>\n`) to the gatherer.
    pub fn set_interval(&mut self, interval: Duration) {
        if let Some(stdin) = self.stdin.as_mut() {
            let ms = interval.as_millis().max(250);
            let _ = writeln!(stdin, "interval {ms}");
            let _ = stdin.flush();
        }
    }

    /// Reads the next [Snapshot] from the gatherer stream. Returns `None` on EOF.
    pub fn next_snapshot(&mut self) -> Option<Snapshot> {
        loop {
            self.line.clear();
            let n = self.stdout.read_line(&mut self.line).ok()?;
            if n == 0 {
                return None;
            }
            let trimmed = self.line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(snap) = serde_json::from_str::<Snapshot>(trimmed) {
                return Some(snap);
            }
        }
    }
}

impl Drop for GathererClient {
    fn drop(&mut self) {
        self.stdin.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_INFO: &str = "[Application]
name=io.github.bjoernhar10.Overlook
runtime=runtime/org.gnome.Platform/x86_64/47

[Instance]
instance-id=123456
app-path=/var/lib/flatpak/app/io.github.bjoernhar10.Overlook/x86_64/stable/abc123/files
runtime-path=/var/lib/flatpak/runtime/org.gnome.Platform/x86_64/47/def456/files
";

    #[test]
    fn parses_app_path_from_flatpak_info() {
        assert_eq!(
            parse_flatpak_info_app_path(SAMPLE_INFO),
            Some(PathBuf::from(
                "/var/lib/flatpak/app/io.github.bjoernhar10.Overlook/x86_64/stable/abc123/files"
            ))
        );
        assert_eq!(
            parse_flatpak_info_app_path("[Application]\nname=foo\n"),
            None
        );
    }

    #[test]
    fn host_gatherer_command_uses_flatpak_spawn() {
        let cmd = host_gatherer_command(Duration::from_millis(500));
        assert_eq!(cmd.get_program(), "flatpak-spawn");
        let args: Vec<_> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args[0], "--host");
        assert_eq!(args[2], "gather");
        assert_eq!(args[3], "--stream");
        assert_eq!(args[4], "--interval-ms");
        assert_eq!(args[5], "500");
    }
}
