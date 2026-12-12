use std::collections::BTreeSet;
use std::sync::{Arc, Weak};

use async_trait::async_trait;
use gatehouse_trace_context::{Operation, Unit};
use gatehouse_wire::{RuntimeCapability, SessionId};
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use tokio::sync::Mutex;

use super::state::{ManagerState, SessionManager};
use crate::CoreError;
use crate::supervision::{
    PersistedActiveSession, PersistedRuntimeRecord, ReconciledRuntime, ReconciledSession,
    ReconciliationReport, SupervisionLedger, unix_timestamp_seconds,
};

/// Wraps an execution backend for one session so every spawned runtime is persisted immediately.
pub(crate) struct SupervisedBackend {
    inner: Arc<dyn ExecutionBackend>,
    // Weak handles break the SessionManager -> ManagedSession -> SupervisedBackend reference cycle.
    state: Weak<Mutex<ManagerState>>,
    ledger: Weak<SupervisionLedger>,
    session_id: SessionId,
    tracked: Mutex<Vec<RuntimeProcessId>>,
}

impl SupervisedBackend {
    pub(super) fn new(
        inner: Arc<dyn ExecutionBackend>,
        manager: &SessionManager,
        session_id: SessionId,
    ) -> Self {
        Self {
            inner,
            state: Arc::downgrade(&manager.state),
            ledger: Arc::downgrade(&manager.ledger),
            session_id,
            tracked: Mutex::new(Vec::new()),
        }
    }

    pub(crate) async fn latest_process_id(&self) -> Option<RuntimeProcessId> {
        self.tracked.lock().await.last().cloned()
    }

    pub(super) async fn cleanup_remaining(&self) {
        let remaining = std::mem::take(&mut *self.tracked.lock().await);
        let session_id = self.session_id.to_string();
        for process_id in remaining {
            let _ = Unit::new(Operation::ContainerCleanup)
                .with_session(&session_id)
                .run_reported(self.inner.destroy(&process_id), RuntimeError::reason)
                .await;
            let _ = self.remove_launched_runtime(&process_id).await;
        }
    }

    async fn record_launched_runtime(
        &self,
        record: PersistedRuntimeRecord,
    ) -> Result<(), CoreError> {
        let (Some(state_arc), Some(ledger)) = (self.state.upgrade(), self.ledger.upgrade()) else {
            return Err(CoreError::SessionUnavailable);
        };
        let now = unix_timestamp_seconds()?;
        let mut state = state_arc.lock().await;
        let mut next = state.snapshot.clone();
        let active = next
            .active_sessions
            .get_mut(&self.session_id)
            .ok_or(CoreError::SessionUnavailable)?;
        active.runtimes.push(record);
        ledger.save(&mut next, now)?;
        state.snapshot = next;
        Ok(())
    }

    async fn remove_launched_runtime(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<(), CoreError> {
        let (Some(state_arc), Some(ledger)) = (self.state.upgrade(), self.ledger.upgrade()) else {
            return Ok(());
        };
        let now = unix_timestamp_seconds()?;
        let mut state = state_arc.lock().await;
        let Some(existing) = state.snapshot.active_sessions.get(&self.session_id) else {
            return Ok(());
        };
        if !existing
            .runtimes
            .iter()
            .any(|runtime| runtime.process_id == process_id.as_str())
        {
            return Ok(());
        }
        let mut next = state.snapshot.clone();
        if let Some(active) = next.active_sessions.get_mut(&self.session_id) {
            active
                .runtimes
                .retain(|runtime| runtime.process_id != process_id.as_str());
        }
        ledger.save(&mut next, now)?;
        state.snapshot = next;
        Ok(())
    }
}

#[async_trait]
impl ExecutionBackend for SupervisedBackend {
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

    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        let session_id = self.session_id.to_string();
        let process = Unit::new(Operation::ContainerCreate)
            .with_session(&session_id)
            .run_reported(self.inner.spawn(spec), RuntimeError::reason)
            .await?;
        let now = unix_timestamp_seconds()
            .map_err(|_| RuntimeError::Backend("system clock unavailable".into()))?;
        let record = PersistedRuntimeRecord {
            process_id: process.id().as_str().to_owned(),
            identity: process.persisted_identity(),
            launched_at_unix_seconds: now,
        };
        if self.record_launched_runtime(record).await.is_err() {
            let _ = self.inner.destroy(process.id()).await;
            return Err(RuntimeError::Backend(
                "could not persist runtime supervision record".into(),
            ));
        }
        self.tracked.lock().await.push(process.id().clone());
        Ok(process)
    }

    async fn inspect(
        &self,
        process_id: &RuntimeProcessId,
    ) -> Result<ProcessInspection, RuntimeError> {
        self.inner.inspect(process_id).await
    }

    async fn destroy(&self, process_id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        let session_id = self.session_id.to_string();
        Unit::new(Operation::ContainerCleanup)
            .with_session(&session_id)
            .run_reported(self.inner.destroy(process_id), RuntimeError::reason)
            .await?;
        self.tracked
            .lock()
            .await
            .retain(|tracked| tracked != process_id);
        let _ = self.remove_launched_runtime(process_id).await;
        Ok(())
    }

    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        if !matches!(
            self.inner.kind(),
            BackendKind::Local | BackendKind::Firemage
        ) {
            let tracked = self.tracked.lock().await;
            if !tracked.contains(&spec.process_id) {
                return Err(RuntimeError::Unsupported(
                    "process outside supervised session",
                ));
            }
        }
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

impl SessionManager {
    pub async fn pending_reconciliation_count(&self) -> usize {
        self.state.lock().await.pending_reconciliation.len()
    }

    /// Reconcile every runtime persisted by a previous orchestrator process before accepting work.
    pub async fn ensure_reconciled(&self) -> Result<ReconciliationReport, CoreError> {
        let _guard = self.reconcile.lock().await;
        let pending = self
            .state
            .lock()
            .await
            .pending_reconciliation
            .values()
            .cloned()
            .collect::<Vec<_>>();
        let mut report = ReconciliationReport::default();
        let mut first_error = None;
        for active in pending {
            match self.reconcile_one_session(&active).await {
                Ok(reconciled) => report.sessions.push(reconciled),
                Err(error) => {
                    first_error.get_or_insert(error);
                }
            }
        }
        if let Some(error) = first_error {
            Err(error)
        } else {
            Ok(report)
        }
    }

    async fn reconcile_one_session(
        &self,
        active: &PersistedActiveSession,
    ) -> Result<ReconciledSession, CoreError> {
        let mut runtimes = Vec::with_capacity(active.runtimes.len());
        if !active.runtimes.is_empty() {
            let backend = self.backends.get(active.backend)?;
            for runtime in &active.runtimes {
                let process_id = RuntimeProcessId::parse(runtime.process_id.clone())
                    .map_err(orch_driver::DriverError::from)?;
                let outcome = backend
                    .reconcile_runtime(&process_id, &runtime.identity)
                    .await
                    .map_err(orch_driver::DriverError::from)?;
                runtimes.push(ReconciledRuntime {
                    process_id: runtime.process_id.clone(),
                    outcome,
                });
            }
        }
        self.paths
            .cleanup_home(&self.paths.home(active.session_id))?;
        let now = unix_timestamp_seconds()?;
        let mut state = self.state.lock().await;
        let mut next = state.snapshot.clone();
        next.active_sessions.remove(&active.session_id);
        next.retired_sessions.insert(active.session_id, now);
        self.ledger.save(&mut next, now)?;
        state.snapshot = next;
        state.pending_reconciliation.remove(&active.session_id);
        Ok(ReconciledSession {
            session_id: active.session_id,
            backend: active.backend,
            phase: active.phase,
            runtimes,
        })
    }
}
