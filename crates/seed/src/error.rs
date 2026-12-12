use std::path::PathBuf;

/// Messages name records and files, never values read from them.
#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    #[error("{0} is unreadable, empty or too large")]
    File(PathBuf),
    #[error("seed file is invalid: {0}")]
    Format(String),
    #[error("seed file is invalid: {0}")]
    Invalid(&'static str),
    #[error("the bootstrap administrator is missing, disabled or no longer an administrator")]
    Administrator,
    #[error("{kind} {id}: {reason}")]
    Record {
        kind: &'static str,
        id: String,
        reason: String,
    },
}

impl SeedError {
    pub(crate) fn record(kind: &'static str, id: &str, reason: &dyn std::fmt::Display) -> Self {
        Self::Record {
            kind,
            id: id.to_owned(),
            reason: reason.to_string(),
        }
    }
}
