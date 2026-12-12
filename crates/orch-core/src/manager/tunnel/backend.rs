use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use std::collections::BTreeSet;
use std::sync::Arc;

/// Wraps an unrestricted local backend so `ServiceTunnels` is advertised and stripped before spawn.
pub(in crate::manager) struct ServiceTunnelsBackend {
    inner: Arc<dyn ExecutionBackend>,
}

impl ServiceTunnelsBackend {
    pub(in crate::manager) fn new(inner: Arc<dyn ExecutionBackend>) -> Self {
        Self { inner }
    }

    fn prepare_spec(&self, spec: &LaunchSpec) -> Result<LaunchSpec, RuntimeError> {
        if !spec.required_capabilities.is_subset(&self.capabilities()) {
            return Err(RuntimeError::Unsupported("required runtime capabilities"));
        }
        let mut inner_spec = spec.clone();
        inner_spec
            .required_capabilities
            .remove(&RuntimeCapability::ServiceTunnels);
        Ok(inner_spec)
    }
}

#[async_trait]
impl ExecutionBackend for ServiceTunnelsBackend {
    fn kind(&self) -> BackendKind {
        self.inner.kind()
    }
    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = self.inner.capabilities();
        caps.insert(RuntimeCapability::ServiceTunnels);
        caps
    }
    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        let inner_spec = self.prepare_spec(spec)?;
        self.inner.ensure_supported(&inner_spec)
    }
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.inner.host_identity(identity).await
    }
    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        let inner_spec = self.prepare_spec(&spec)?;
        self.inner.spawn(inner_spec).await
    }
    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        self.inner.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.inner.destroy(id).await
    }
    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        self.inner.spawn_pty(spec).await
    }
    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.inner.reconcile_runtime(process_id, identity).await
    }
}
