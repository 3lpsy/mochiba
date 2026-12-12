use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClaudeWireError {
    #[error("Claude JSONL payload exceeds the configured {limit}-byte limit")]
    TooLarge { limit: usize },
    #[error("Claude JSONL payload is not valid JSON: {0}")]
    InvalidJson(#[source] serde_json::Error),
    #[error("Claude wire field {field} is invalid: {message}")]
    Invalid {
        field: String,
        message: &'static str,
    },
}

impl ClaudeWireError {
    pub(crate) fn invalid(field: impl Into<String>, message: &'static str) -> Self {
        Self::Invalid {
            field: field.into(),
            message,
        }
    }
}
