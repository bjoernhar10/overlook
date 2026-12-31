//! Errors of process and service actions.

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActionError {
    /// Missing permission; the UI may offer a privileged action after confirmation.
    #[error("Permission denied")]
    PermissionDenied,
    /// Process or service does not exist (any more).
    #[error("Not found")]
    NotFound,
    /// Action is not supported (yet).
    #[error("Not supported")]
    Unsupported,
    /// The system D-Bus or the systemd connection could not be reached.
    /// The message contains "D-Bus".
    #[error("D-Bus unavailable: {0}")]
    BusUnavailable(String),
    /// systemd finished the job without executing it successfully.
    /// Possible values: failed, dependency, timeout, canceled.
    #[error("systemd job failed: {result}")]
    JobFailed { result: String },
    #[error("{0}")]
    Other(String),
}
