use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout};
use tokio::sync::{Mutex, oneshot, watch};

use super::pty_session::remove_sandbox_dir_if_present;
use crate::network::{PastaHandle, UdsEgressBridge};
use crate::platform::{kill_process_group_if_present, signal_process_group};
use crate::reconcile::is_verified_process_with_pgrp;

/// Running bubblewrap sandbox process supervised lock-free so `wait`, `inspect`, and `destroy` never deadlock.
pub(crate) struct BwrapProcess {
    id: RuntimeProcessId,
    pid: u32,
    pgid: u32,
    start_time_ticks: Option<u64>,
    identity: PersistedRuntimeIdentity,
    endpoints: Vec<ProcessEndpoint>,
    stdin: Mutex<Option<ChildStdin>>,
    stdout: Mutex<ChildStdout>,
    stderr: Mutex<ChildStderr>,
    is_reaped: Arc<AtomicBool>,
    exit_rx: watch::Receiver<Option<ProcessExit>>,
    cleanup_rx: watch::Receiver<bool>,
    destroy_tx: Mutex<Option<oneshot::Sender<()>>>,
}

impl BwrapProcess {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        id: RuntimeProcessId,
        pid: u32,
        process_group_id: u32,
        start_time_ticks: Option<u64>,
        identity: PersistedRuntimeIdentity,
        endpoints: Vec<ProcessEndpoint>,
        mut child: Child,
        pasta: Option<PastaHandle>,
        uds_bridge: Option<UdsEgressBridge>,
        sandbox_state_dir: PathBuf,
    ) -> Result<Arc<Self>, RuntimeError> {
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| RuntimeError::Backend("bubblewrap stdin was not piped".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| RuntimeError::Backend("bubblewrap stdout was not piped".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| RuntimeError::Backend("bubblewrap stderr was not piped".into()))?;

        let is_reaped = Arc::new(AtomicBool::new(false));
        let (exit_tx, exit_rx) = watch::channel(None);
        let (cleanup_tx, cleanup_rx) = watch::channel(false);
        let (destroy_tx, mut destroy_rx) = oneshot::channel();
        let supervisor_reaped = Arc::clone(&is_reaped);

        tokio::spawn(async move {
            let status = tokio::select! {
                res = child.wait() => {
                    supervisor_reaped.store(true, Ordering::Release);
                    res.ok()
                }
                _ = &mut destroy_rx => {
                    // Signal process group BEFORE reaping so the PGID cannot be recycled first.
                    let _ = kill_process_group_if_present(process_group_id);
                    let _ = child.start_kill();
                    let res = child.wait().await;
                    supervisor_reaped.store(true, Ordering::Release);
                    res.ok()
                }
            };
            let exit = status.map_or(
                ProcessExit {
                    code: None,
                    signal: None,
                    is_success: false,
                },
                process_exit,
            );
            let _ = exit_tx.send(Some(exit));
            if let Some(p) = pasta {
                p.terminate().await;
            }
            if let Some(mut b) = uds_bridge {
                b.shutdown();
            }
            remove_sandbox_dir_if_present(&sandbox_state_dir);
            let _ = cleanup_tx.send(true);
        });

        Ok(Arc::new(Self {
            id,
            pid,
            pgid: process_group_id,
            start_time_ticks,
            identity,
            endpoints,
            stdin: Mutex::new(Some(stdin)),
            stdout: Mutex::new(stdout),
            stderr: Mutex::new(stderr),
            is_reaped,
            exit_rx,
            cleanup_rx,
            destroy_tx: Mutex::new(Some(destroy_tx)),
        }))
    }

    pub(crate) fn inspect(&self) -> Option<ProcessExit> {
        *self.exit_rx.borrow()
    }

    pub(crate) async fn destroy(&self) -> Result<(), RuntimeError> {
        if let Some(tx) = self.destroy_tx.lock().await.take() {
            let _ = tx.send(());
        }
        let mut rx = self.cleanup_rx.clone();
        let _ = rx.wait_for(|&done| done).await;
        Ok(())
    }
}

#[async_trait]
impl RunningProcess for BwrapProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        self.identity.clone()
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        let mut stdin = self.stdin.lock().await;
        let stdin = stdin
            .as_mut()
            .ok_or_else(|| RuntimeError::ProcessUnavailable(self.id.to_string()))?;
        stdin
            .write_all(bytes)
            .await
            .map_err(|e| RuntimeError::io("write bubblewrap stdin", e))?;
        stdin
            .flush()
            .await
            .map_err(|e| RuntimeError::io("flush bubblewrap stdin", e))
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        let mut stdin = self.stdin.lock().await;
        if let Some(mut handle) = stdin.take() {
            handle
                .shutdown()
                .await
                .map_err(|e| RuntimeError::io("close bubblewrap stdin", e))?;
        }
        Ok(())
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        read_stream(&mut *self.stdout.lock().await, "read bubblewrap stdout").await
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        read_stream(&mut *self.stderr.lock().await, "read bubblewrap stderr").await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        if self.is_reaped.load(Ordering::Acquire) || self.exit_rx.borrow().is_some() {
            return Err(RuntimeError::ProcessUnavailable(self.id.to_string()));
        }
        if let Some(expected_start) = self.start_time_ticks
            && !is_verified_process_with_pgrp(self.pid, expected_start, self.pgid)?
        {
            return Err(RuntimeError::ProcessUnavailable(self.id.to_string()));
        }
        signal_process_group(self.pgid, signal)
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        let mut rx = self.exit_rx.clone();
        let exit = rx
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|v| *v)
            .ok_or_else(|| RuntimeError::ProcessUnavailable(self.id.to_string()))?;
        let mut cleanup = self.cleanup_rx.clone();
        let _ = cleanup.wait_for(|&done| done).await;
        Ok(exit)
    }
}

async fn read_stream<R: AsyncReadExt + Unpin>(
    stream: &mut R,
    operation: &'static str,
) -> Result<Option<Bytes>, RuntimeError> {
    let mut buffer = vec![0_u8; 8_192];
    let count = stream
        .read(&mut buffer)
        .await
        .map_err(|error| RuntimeError::io(operation, error))?;
    if count == 0 {
        Ok(None)
    } else {
        buffer.truncate(count);
        Ok(Some(Bytes::from(buffer)))
    }
}

fn process_exit(status: std::process::ExitStatus) -> ProcessExit {
    #[cfg(unix)]
    let signal = {
        use std::os::unix::process::ExitStatusExt;
        status.signal()
    };
    #[cfg(not(unix))]
    let signal = None;
    ProcessExit {
        code: status.code(),
        signal,
        is_success: status.success(),
    }
}
