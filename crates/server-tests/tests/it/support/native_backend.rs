use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::*;
use orch_testkit::{ProcessScript, ScriptedBackend};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::watch;

/// Keep the scripted provider idle until a real user command reaches its stdin.
pub struct NativeBackend(pub ScriptedBackend);
impl NativeBackend {
    pub fn new(lines: Vec<String>) -> Self {
        Self(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::stdout_lines(lines)],
        ))
    }
}
#[async_trait]
impl ExecutionBackend for NativeBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Local
    }
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.0.host_identity(identity).await
    }
    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        let (release, _) = watch::channel(false);
        Ok(Arc::new(NativeProcess {
            inner: self.0.spawn(spec).await?,
            is_initialized: AtomicBool::new(false),
            release,
        }))
    }
    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        self.0.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.0.destroy(id).await
    }
    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.0.reconcile_runtime(process_id, identity).await
    }
}
struct NativeProcess {
    inner: Arc<dyn RunningProcess>,
    is_initialized: AtomicBool,
    release: watch::Sender<bool>,
}
#[async_trait]
impl RunningProcess for NativeProcess {
    fn id(&self) -> &RuntimeProcessId {
        self.inner.id()
    }
    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        self.inner.persisted_identity()
    }
    fn endpoints(&self) -> &[ProcessEndpoint] {
        self.inner.endpoints()
    }
    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        self.inner.write_stdin(bytes).await?;
        let message: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        if message["type"] == "user" {
            self.release.send_replace(true);
        }
        Ok(())
    }
    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        self.inner.close_stdin().await
    }
    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        if self.is_initialized.swap(true, Ordering::SeqCst) {
            self.release
                .subscribe()
                .wait_for(|released| *released)
                .await
                .unwrap();
        }
        self.inner.read_stdout().await
    }
    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        self.inner.read_stderr().await
    }
    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.release.send_replace(true);
        self.inner.signal(signal).await
    }
    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        self.inner.wait().await
    }
}
