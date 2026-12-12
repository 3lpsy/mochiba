use std::io;
use std::path::PathBuf;

use gatehouse_wire::ValidationErrors;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AssetError {
    #[error("safe asset materialization is unsupported on this platform")]
    UnsupportedTarget,
    #[error("asset manifest is structurally invalid: {0}")]
    Invalid(#[from] ValidationErrors),
    #[error("asset target is duplicated: {0}")]
    DuplicateTarget(String),
    #[error("asset collection exceeds the configured {limit}-byte limit")]
    CollectionTooLarge { limit: usize },
    #[error("asset path is unsafe: {0}")]
    UnsafePath(PathBuf),
    #[error("asset target already exists: {0}")]
    TargetExists(PathBuf),
    #[error("{count} materialized workspace path(s) could not be safely removed")]
    CleanupIncomplete { count: usize },
    #[error("{operation} failed for {path}: {source}")]
    Io {
        operation: &'static str,
        path: PathBuf,
        #[source]
        source: io::Error,
    },
}

impl AssetError {
    pub(crate) fn io(operation: &'static str, path: PathBuf, source: io::Error) -> Self {
        Self::Io {
            operation,
            path,
            source,
        }
    }
}
