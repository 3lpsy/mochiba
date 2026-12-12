use std::io;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RuntimeError {
    #[error("invalid launch field {field}: {message}")]
    InvalidLaunch {
        field: &'static str,
        message: String,
    },
    #[error("{operation} failed: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("execution backend does not support {0}")]
    Unsupported(&'static str),
    #[error("process {0} is no longer available")]
    ProcessUnavailable(String),
    #[error("execution backend failed: {0}")]
    Backend(String),
    #[error("process output exceeded its configured limit")]
    OutputTooLarge,
    #[error("{0} timed out")]
    Timeout(&'static str),
}

impl RuntimeError {
    /// A fixed name for the failure, for lines a backend's own message must not reach.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::InvalidLaunch { field, .. } => field,
            Self::Io { operation, .. } | Self::Timeout(operation) => operation,
            Self::Unsupported(capability) => capability,
            Self::ProcessUnavailable(_) => "process_unavailable",
            Self::Backend(_) => "backend_failed",
            Self::OutputTooLarge => "output_too_large",
        }
    }

    pub fn invalid(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidLaunch {
            field,
            message: message.into(),
        }
    }

    pub fn io(operation: &'static str, source: io::Error) -> Self {
        Self::Io { operation, source }
    }
}
