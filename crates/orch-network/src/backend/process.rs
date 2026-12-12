use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId,
};
use std::sync::{Arc, Mutex};

pub(super) struct ProxyProcess<L: Send + 'static> {
    pub(super) inner: Arc<dyn RunningProcess>,
    pub(super) lease: Arc<Mutex<Option<L>>>,
}

impl<L: Send + 'static> Drop for ProxyProcess<L> {
    fn drop(&mut self) {
        if let Ok(mut lease) = self.lease.lock() {
            lease.take();
        }
    }
}

#[async_trait]
impl<L: Send + 'static> RunningProcess for ProxyProcess<L> {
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
        self.inner.write_stdin(bytes).await
    }
    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        self.inner.close_stdin().await
    }
    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        self.inner.read_stdout().await
    }
    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        self.inner.read_stderr().await
    }
    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.inner.signal(signal).await
    }
    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        let exit = self.inner.wait().await?;
        self.lease
            .lock()
            .map_err(|_| RuntimeError::Backend("proxy lease lock poisoned".into()))?
            .take();
        Ok(exit)
    }
}
