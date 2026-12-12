use async_trait::async_trait;
use orch_runtime::{NetworkIsolationSpec, RuntimeError};

use super::model::{AppliedRuleHandle, EnforcementTarget, EnforcerStatus};

/// Backend-specific packet or policy firewall enforcer for session network isolation.
#[async_trait]
pub trait NetworkEnforcer: Send + Sync {
    async fn verify(&self) -> Result<EnforcerStatus, RuntimeError>;
    fn is_verified(&self) -> bool;
    async fn apply(
        &self,
        target: &EnforcementTarget,
        isolation: &NetworkIsolationSpec,
    ) -> Result<AppliedRuleHandle, RuntimeError>;
    async fn remove(&self, handle_id: &str) -> Result<(), RuntimeError>;
}
