use async_trait::async_trait;
use uuid::Uuid;

use crate::Bootstrap;

#[derive(Debug, thiserror::Error)]
pub enum DeployError {
    #[error("invalid worker template")]
    Invalid,
    #[error("compute backend unavailable")]
    Unavailable,
    #[error("worker identity conflicts with an existing resource")]
    Conflict,
}

#[async_trait]
pub trait Backend: Send + Sync {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError>;
    /// Success means this lease's resource is gone, including after interrupted provisioning.
    async fn destroy(&self, id: Uuid) -> Result<(), DeployError>;
    /// Return the lease IDs of live resources currently managed by this backend.
    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        Ok(Vec::new())
    }
}
