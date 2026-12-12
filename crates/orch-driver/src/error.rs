use gatehouse_wire::{HarnessKind, ValidationErrors};
use orch_runtime::RuntimeError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum DriverError {
    #[error("driver input is structurally invalid: {0}")]
    InvalidInput(#[from] ValidationErrors),
    #[error("driver launch field {field} is invalid: {message}")]
    InvalidContext {
        field: &'static str,
        message: String,
    },
    #[error("{0}")]
    Runtime(#[from] RuntimeError),
    #[error("{harness} protocol failed: {message}")]
    Protocol {
        harness: HarnessKind,
        message: String,
    },
    #[error("{harness} does not support {operation}")]
    Unsupported {
        harness: HarnessKind,
        operation: &'static str,
    },
    #[error("{0} session is closed")]
    Closed(HarnessKind),
    #[error("{0} operation timed out")]
    Timeout(HarnessKind),
    #[error("driver registry already contains {0}")]
    Duplicate(HarnessKind),
    #[error("driver registry does not contain {0}")]
    Missing(HarnessKind),
}

impl DriverError {
    pub fn context(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidContext {
            field,
            message: message.into(),
        }
    }

    pub fn protocol(harness: HarnessKind, message: impl Into<String>) -> Self {
        Self::Protocol {
            harness,
            message: message.into(),
        }
    }
}
