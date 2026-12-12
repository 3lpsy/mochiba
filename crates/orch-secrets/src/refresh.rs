use async_trait::async_trait;
use gatehouse_wire::{AuthRefreshMetadata, HarnessKind};
use orch_runtime::SecretString;

use crate::SecretError;

/// Launch-time native auth file fingerprint used to detect session refreshes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedAuthSnapshot {
    pub credential_id: String,
    pub expected_version: u64,
    pub harness: HarnessKind,
    pub initial_digest: [u8; 32],
}

/// Persists validated refreshed native subscription auth files back to Gatehouse.
#[async_trait]
pub trait AuthRefresher: Send + Sync {
    async fn refresh_auth(
        &self,
        metadata: &AuthRefreshMetadata,
        auth: &SecretString,
    ) -> Result<u64, SecretError>;
}
