use std::io;
use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("configuration variable {name} is invalid: {message}")]
    InvalidVariable { name: &'static str, message: String },
    #[error("configuration field {field} is invalid: {message}")]
    InvalidField {
        field: &'static str,
        message: String,
    },
    #[error("configuration file was not found: {0}")]
    FileNotFound(PathBuf),
    #[error("could not read configuration file {path}: {source}")]
    ReadFile {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("configuration file exceeds its {limit}-byte limit: {path}")]
    FileTooLarge { path: PathBuf, limit: u64 },
    #[error("could not parse configuration file {path}: {message}")]
    ParseFile { path: PathBuf, message: String },
    #[error("could not resolve current directory: {0}")]
    CurrentDirectory(io::Error),
}

impl ConfigError {
    pub(crate) fn variable(name: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidVariable {
            name,
            message: message.into(),
        }
    }

    pub(crate) fn field(field: &'static str, message: impl Into<String>) -> Self {
        Self::InvalidField {
            field,
            message: message.into(),
        }
    }
}
