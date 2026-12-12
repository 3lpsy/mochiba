use std::io;

use gatehouse_wire::ValidationErrors;
use orch_assets::AssetError;
use orch_driver::DriverError;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error(transparent)]
    WorkspaceGit(#[from] orch_workspace_git::GitError),
    #[error(transparent)]
    Network(#[from] orch_network::NetworkError),
    #[error("{0}")]
    Secret(#[from] orch_secrets::SecretError),
    #[error(transparent)]
    Usage(#[from] orch_usage::UsageError),
    #[error(transparent)]
    Filesystem(#[from] orch_filesystem::FilesystemError),
    #[error("request is structurally invalid: {0}")]
    Invalid(#[from] ValidationErrors),
    #[error("request is not authorized: {0}")]
    Unauthorized(&'static str),
    #[error("session is unavailable")]
    SessionUnavailable,
    #[error("request conflicts with existing orchestrator state: {0}")]
    Conflict(&'static str),
    #[error("orchestrator capacity is exhausted")]
    CapacityExhausted,
    #[error("{0}")]
    Driver(#[from] DriverError),
    #[error("{0}")]
    Asset(#[from] AssetError),
    #[error("{0}")]
    AssetFetch(#[from] orch_assets::AssetFetchError),
    #[error("{operation} failed: {source}")]
    Io {
        operation: &'static str,
        #[source]
        source: io::Error,
    },
    #[error("system clock is before the Unix epoch")]
    InvalidClock,
    #[error("could not encode an idempotency receipt: {0}")]
    ReceiptEncoding(serde_json::Error),
    #[error("supervision ledger is invalid: {0}")]
    Supervision(&'static str),
}

impl CoreError {
    /// A fixed name for why the request failed: what log lines and a unit's closing line
    /// say, since the error's text can hold a harness's own words or a path.
    pub fn reason(&self) -> &'static str {
        match self {
            Self::WorkspaceGit(_) => "workspace_git_failed",
            Self::Network(_) => "network_policy_failed",
            Self::Secret(_) => "credential_access_failed",
            Self::Usage(_) => "usage_recording_failed",
            Self::Filesystem(_) => "filesystem_failed",
            Self::Invalid(_) => "invalid_request",
            Self::Unauthorized(reason) | Self::Conflict(reason) | Self::Supervision(reason) => {
                reason
            }
            Self::SessionUnavailable => "session_unavailable",
            Self::CapacityExhausted => "capacity_exhausted",
            Self::Driver(_) => "harness_driver_failed",
            Self::Asset(_) => "asset_distribution_failed",
            Self::AssetFetch(_) => "remote_asset_delivery_failed",
            Self::Io { operation, .. } => operation,
            Self::InvalidClock => "invalid_clock",
            Self::ReceiptEncoding(_) => "receipt_encoding_failed",
        }
    }

    pub(crate) fn io(operation: &'static str, source: io::Error) -> Self {
        Self::Io { operation, source }
    }
}
