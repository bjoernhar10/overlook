//! Fehler von Prozess- und Dienstaktionen.

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActionError {
    /// Fehlende Berechtigung; die UI kann nach Rückfrage eine privilegierte Aktion anbieten.
    #[error("Keine Berechtigung")]
    PermissionDenied,
    /// Prozess oder Dienst existiert nicht (mehr).
    #[error("Nicht gefunden")]
    NotFound,
    /// Aktion wird (noch) nicht unterstützt.
    #[error("Nicht unterstützt")]
    Unsupported,
    #[error("{0}")]
    Other(String),
}
