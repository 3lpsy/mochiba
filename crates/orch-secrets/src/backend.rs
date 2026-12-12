use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use gatehouse_wire::RuntimeCapability;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};

use crate::{CredentialBroker, SessionSecrets, StagedAuthSnapshot};

pub struct CredentialBackend {
    inner: Arc<dyn ExecutionBackend>,
    broker: Arc<dyn CredentialBroker>,
    secrets: SessionSecrets,
    staged_auth: Option<Arc<Mutex<Option<StagedAuthSnapshot>>>>,
}

impl CredentialBackend {
    pub fn new(
        inner: Arc<dyn ExecutionBackend>,
        broker: Arc<dyn CredentialBroker>,
        secrets: SessionSecrets,
    ) -> Self {
        Self {
            inner,
            broker,
            secrets,
            staged_auth: None,
        }
    }

    pub fn new_with_auth_tracker(
        inner: Arc<dyn ExecutionBackend>,
        broker: Arc<dyn CredentialBroker>,
        secrets: SessionSecrets,
        staged_auth: Arc<Mutex<Option<StagedAuthSnapshot>>>,
    ) -> Self {
        Self {
            inner,
            broker,
            secrets,
            staged_auth: Some(staged_auth),
        }
    }
}

#[async_trait]
impl ExecutionBackend for CredentialBackend {
    fn kind(&self) -> BackendKind {
        self.inner.kind()
    }
    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        self.inner.capabilities()
    }
    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        self.inner.ensure_supported(spec)
    }

    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.inner.host_identity(identity).await
    }

    async fn spawn(&self, mut spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.inner.ensure_supported(&spec)?;
        let broker = self.broker.clone();
        let secrets = self.secrets.clone();
        let tracker = self.staged_auth.clone();
        let spec = tokio::task::spawn_blocking(move || {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| RuntimeError::Backend("system clock unavailable".into()))?
                .as_secs();
            let snapshot = secrets
                .apply_to_tracked(broker.as_ref(), &mut spec, now)
                .map_err(|error| RuntimeError::Backend(error.to_string()))?;
            if let (Some(slot), Some(snapshot)) = (tracker, snapshot)
                && let Ok(mut guard) = slot.lock()
            {
                *guard = Some(snapshot);
            }
            Ok::<_, RuntimeError>(spec)
        })
        .await
        .map_err(|_| RuntimeError::Backend("credential redemption task failed".into()))??;
        self.inner.spawn(spec).await
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        self.inner.inspect(process_id).await
    }
    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.inner.destroy(process_id).await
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
