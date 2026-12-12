use crate::guest::Guest;
use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use orch_runtime_local::{LocalBackend, LocalBackendConfig};
use std::{collections::BTreeSet, sync::Arc};

/// Runs the harness in the enrolled guest. Firemage controls isolation at the VM boundary.
pub struct FiremageBackend {
    guest: Guest,
    processes: LocalBackend,
}

impl FiremageBackend {
    pub fn discover() -> Result<Self, RuntimeError> {
        Ok(Self {
            guest: Guest::discover()?,
            processes: LocalBackend::new(LocalBackendConfig::default()),
        })
    }
}

#[async_trait]
impl ExecutionBackend for FiremageBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Firemage
    }
    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        self.processes.capabilities()
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        if spec.identity != RuntimeIdentity::Current {
            return Err(RuntimeError::Unsupported(
                "Firemage requires the enrolled guest identity",
            ));
        }
        self.processes.ensure_supported(spec)
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        if *identity != RuntimeIdentity::Current {
            return Err(RuntimeError::Unsupported(
                "Firemage requires the enrolled guest identity",
            ));
        }
        self.processes.host_identity(identity).await
    }

    async fn spawn(&self, mut spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.ensure_supported(&spec)?;
        self.guest.apply(&mut spec.environment)?;
        self.processes.spawn(spec).await
    }

    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        self.processes.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.processes.destroy(id).await
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        if spec.identity != RuntimeIdentity::Current {
            return Err(RuntimeError::Unsupported(
                "Firemage requires the enrolled guest identity",
            ));
        }
        self.processes.spawn_pty(spec).await
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.processes.reconcile_runtime(process_id, identity).await
    }
}

#[cfg(all(test, unix))]
mod tests;
