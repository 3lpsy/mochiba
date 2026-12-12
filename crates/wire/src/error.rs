use serde::{Deserialize, Serialize};
use thiserror::Error;

/// One stable, machine-readable structural validation failure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Violation {
    pub field: String,
    pub code: String,
    pub message: String,
}

impl Violation {
    pub(crate) fn new(field: &str, code: &str, message: &str) -> Self {
        Self {
            field: field.to_owned(),
            code: code.to_owned(),
            message: message.to_owned(),
        }
    }
}

/// All structural failures found while decoding a wire value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("wire value has {count} structural validation error(s)", count = .violations.len())]
pub struct ValidationErrors {
    violations: Vec<Violation>,
}

impl ValidationErrors {
    pub fn one(field: &str, code: &str, message: &str) -> Self {
        Self {
            violations: vec![Violation::new(field, code, message)],
        }
    }

    pub fn violations(&self) -> &[Violation] {
        &self.violations
    }

    pub(crate) fn from_violations(violations: Vec<Violation>) -> Self {
        Self { violations }
    }
}
