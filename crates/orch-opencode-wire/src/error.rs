use thiserror::Error;

#[derive(Debug, Error)]
pub enum OpenCodeWireError {
    #[error("OpenCode payload exceeds its {limit}-byte limit")]
    TooLarge { limit: usize },
    #[error("OpenCode payload is not valid JSON: {0}")]
    Json(#[source] serde_json::Error),
    #[error("OpenCode field {field} is invalid: {message}")]
    Invalid {
        field: String,
        message: &'static str,
    },
}

impl OpenCodeWireError {
    pub(crate) fn invalid(field: impl Into<String>, message: &'static str) -> Self {
        Self::Invalid {
            field: field.into(),
            message,
        }
    }

    pub(crate) fn json(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}
