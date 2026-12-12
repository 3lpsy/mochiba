use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::CredentialLease;
use orch_docker::{ContainerCommandRunner, DockerBackend, NetworkEnforcer, PtyLauncher};
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use orch_secrets::{CredentialBroker, SessionCredentialScope};

use crate::PodmanBackendConfig;

pub struct PodmanBackend(DockerBackend);

impl PodmanBackend {
    pub fn new(config: PodmanBackendConfig) -> Result<Self, RuntimeError> {
        DockerBackend::new_podman(config).map(Self)
    }

    pub fn with_registry_access(
        self,
        broker: Arc<dyn CredentialBroker>,
        lease: CredentialLease,
        scope: SessionCredentialScope,
        username: String,
    ) -> Result<Self, RuntimeError> {
        self.0
            .with_registry_access(broker, lease, scope, username)
            .map(Self)
    }

    #[must_use]
    pub fn with_network_enforcer(self, enforcer: Arc<dyn NetworkEnforcer>) -> Self {
        Self(self.0.with_network_enforcer(enforcer))
    }

    #[must_use]
    pub fn with_command_runner(self, runner: Arc<dyn ContainerCommandRunner>) -> Self {
        Self(self.0.with_command_runner(runner))
    }

    #[must_use]
    pub fn with_pty_launcher(self, launcher: Arc<dyn PtyLauncher>) -> Self {
        Self(self.0.with_pty_launcher(launcher))
    }

    pub async fn verify_network_isolation(&self) -> Result<bool, RuntimeError> {
        self.0.verify_network_isolation().await
    }
}

#[async_trait]
impl ExecutionBackend for PodmanBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Podman
    }

    fn capabilities(&self) -> std::collections::BTreeSet<gatehouse_wire::RuntimeCapability> {
        self.0.capabilities()
    }

    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        self.0.ensure_supported(spec)
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.0.host_identity(identity).await
    }

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.0.spawn(spec).await
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        self.0.inspect(process_id).await
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.0.destroy(process_id).await
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        self.0.spawn_pty(spec).await
    }

    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.0.reconcile_runtime(process_id, identity).await
    }
}
