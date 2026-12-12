use std::sync::Arc;

use async_trait::async_trait;

use crate::{
    LaunchSpec, PersistedRuntimeIdentity, ProcessExit, PtySession, PtySpec, RunningProcess,
    RuntimeError, RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};

pub use gatehouse_wire::RuntimeBackend as BackendKind;

/// Verified host Unix owner corresponding to a session's runtime identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HostIdentity {
    pub uid: u32,
    pub gid: u32,
}

impl HostIdentity {
    /// Return the daemon's current effective UID and GID on Unix platforms.
    #[cfg(unix)]
    pub fn current() -> Self {
        Self {
            uid: nix::unistd::geteuid().as_raw(),
            gid: nix::unistd::getegid().as_raw(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProcessInspection {
    Running,
    Exited(ProcessExit),
    Missing,
}

#[async_trait]
pub trait ExecutionBackend: Send + Sync {
    fn kind(&self) -> BackendKind;

    /// Report only mechanisms actually enforced for this launch.
    fn capabilities(&self) -> std::collections::BTreeSet<gatehouse_wire::RuntimeCapability> {
        std::collections::BTreeSet::new()
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        spec.ensure_valid()?;
        if spec.network == crate::NetworkPolicy::Policy {
            return Err(RuntimeError::Unsupported(
                "network policy requires a policy proxy wrapper",
            ));
        }
        if !spec.required_capabilities.is_subset(&self.capabilities()) {
            return Err(RuntimeError::Unsupported("required runtime capability"));
        }
        Ok(())
    }

    /// Resolve the validated host UID/GID for workspace files created for `identity`.
    /// Returns `Ok(None)` when the backend has no verified host identity mapping.
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        let _ = identity;
        Ok(None)
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError>;

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError>;

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError>;

    /// Spawn an interactive PTY attached to the session's running environment.
    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        let _ = spec;
        Err(RuntimeError::Unsupported("runtime PTY execution"))
    }

    /// Reconcile a persisted runtime left by a previous orchestrator instance.
    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        identity.ensure_valid()?;
        match self.inspect(process_id).await? {
            ProcessInspection::Missing => Ok(RuntimeReconcileOutcome::AlreadyExited),
            ProcessInspection::Exited(_) => {
                self.destroy(process_id).await?;
                Ok(RuntimeReconcileOutcome::AlreadyExited)
            }
            ProcessInspection::Running => {
                self.destroy(process_id).await?;
                Ok(RuntimeReconcileOutcome::Terminated)
            }
        }
    }
}
