use thiserror::Error;

#[derive(Debug, Error)]
pub enum WireError {
    #[error("Codex JSON is malformed: {0}")]
    MalformedJson(#[from] serde_json::Error),
    #[error("Codex field {field} is invalid: {message}")]
    InvalidField {
        field: &'static str,
        message: &'static str,
    },
    #[error("Codex message has an invalid JSON-RPC shape")]
    InvalidMessage,
    #[error("Codex method {0} is not supported")]
    UnsupportedRequest(String),
}

impl WireError {
    pub(crate) const fn invalid(field: &'static str, message: &'static str) -> Self {
        Self::InvalidField { field, message }
    }
}
