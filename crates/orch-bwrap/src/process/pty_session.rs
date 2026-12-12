use std::path::Path;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{ProcessSignal, PtySession, RuntimeError};
use tokio::sync::Mutex;

use crate::network::PastaHandle;

/// Interactive bubblewrap PTY session owning any per-PTY `pasta` helper lifecycle.
pub(crate) struct BwrapPtySession {
    inner: Arc<dyn PtySession>,
    pasta: Mutex<Option<PastaHandle>>,
}

impl BwrapPtySession {
    pub(crate) fn new(inner: Arc<dyn PtySession>, pasta: Option<PastaHandle>) -> Self {
        Self {
            inner,
            pasta: Mutex::new(pasta),
        }
    }
}

#[async_trait]
impl PtySession for BwrapPtySession {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError> {
        self.inner.read().await
    }

    async fn write(&self, data: &[u8]) -> Result<(), RuntimeError> {
        self.inner.write(data).await
    }

    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError> {
        self.inner.resize(columns, rows).await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.inner.signal(signal).await
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        let close_result = self.inner.close().await;
        if let Some(pasta) = self.pasta.lock().await.take() {
            pasta.terminate().await;
        }
        close_result
    }
}

/// Remove a non-symlink sandbox state directory if it still exists on disk.
pub(crate) fn remove_sandbox_dir_if_present(dir: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(dir)
        && !meta.file_type().is_symlink()
        && meta.is_dir()
    {
        let _ = std::fs::remove_dir_all(dir);
    }
}
