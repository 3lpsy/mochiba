#[derive(Debug, thiserror::Error)]
pub enum UsageError {
    #[error("invalid usage: {0}")]
    Invalid(String),
    #[error("usage journal is full")]
    Full,
    #[error("usage identity conflicts with an existing observation")]
    Conflict,
    #[error("usage access denied")]
    Denied,
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
}
