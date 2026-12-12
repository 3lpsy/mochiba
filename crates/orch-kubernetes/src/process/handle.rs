use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessInspection, ProcessSignal,
    RunningProcess, RuntimeError, RuntimeProcessId,
};
use tokio::io::WriteHalf;
use tokio::sync::{Mutex, mpsc};
use tokio::task::AbortHandle;

use super::portforward::PortForwardManager;
use super::streams::StderrRing;
use crate::client::{K8sClient, inspect_pod_status};
use crate::ws::{AsyncStream, CHANNEL_CLOSE, CHANNEL_STDIN, send_client_frame};

const STDIN_CHUNK_BYTES: usize = 32_768;

pub(crate) struct KubernetesProcess {
    pub(super) id: RuntimeProcessId,
    pub(super) namespace: String,
    pub(super) pod_name: String,
    pub(super) pod_uid: String,
    pub(super) secret_name: Option<String>,
    pub(super) network_policy_name: Option<String>,
    pub(super) workspace_secret_name: Option<String>,
    pub(super) endpoints: Vec<ProcessEndpoint>,
    pub(super) port_forward: Option<PortForwardManager>,
    pub(super) client: K8sClient,
    pub(super) termination_grace_seconds: u64,
    pub(super) poll_interval: Duration,
    pub(super) stdin: Mutex<StdinState>,
    pub(super) stdout: Mutex<mpsc::Receiver<Result<Bytes, RuntimeError>>>,
    pub(super) stderr: Arc<StderrRing>,
    pub(super) exit: Mutex<Option<ProcessExit>>,
    pub(super) is_killed: AtomicBool,
    pub(super) reader_abort: std::sync::Mutex<Option<AbortHandle>>,
}

pub(super) enum StdinState {
    Attached {
        writer: Arc<Mutex<WriteHalf<Box<dyn AsyncStream>>>>,
        is_v5: bool,
    },
    Unsupported,
    Closed,
}

pub(crate) struct ProcessParams {
    pub id: RuntimeProcessId,
    pub namespace: String,
    pub pod_name: String,
    pub pod_uid: String,
    pub secret_name: Option<String>,
    pub network_policy_name: Option<String>,
    pub workspace_secret_name: Option<String>,
    pub endpoints: Vec<ProcessEndpoint>,
    pub port_forward: Option<PortForwardManager>,
    pub client: K8sClient,
    pub termination_grace_seconds: u64,
    pub poll_interval: Duration,
}

impl KubernetesProcess {
    pub(crate) fn abort_streams(&self) {
        if let Ok(mut guard) = self.reader_abort.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
        if let Some(pf) = &self.port_forward {
            pf.abort();
        }
    }
}

impl Drop for KubernetesProcess {
    fn drop(&mut self) {
        self.abort_streams();
    }
}

#[async_trait]
impl RunningProcess for KubernetesProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        PersistedRuntimeIdentity::KubernetesPod {
            namespace: self.namespace.clone(),
            pod_name: self.pod_name.clone(),
            pod_uid: self.pod_uid.clone(),
            secret_name: self.secret_name.clone(),
            network_policy_name: self.network_policy_name.clone(),
            workspace_secret_name: self.workspace_secret_name.clone(),
        }
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        let writer = {
            let state = self.stdin.lock().await;
            match &*state {
                StdinState::Attached { writer, .. } => Arc::clone(writer),
                StdinState::Unsupported => {
                    return Err(RuntimeError::Unsupported("Kubernetes pod stdin attach"));
                }
                StdinState::Closed => {
                    return Err(RuntimeError::ProcessUnavailable(self.id.to_string()));
                }
            }
        };
        let mut guard = writer.lock().await;
        for chunk in bytes.chunks(STDIN_CHUNK_BYTES) {
            let mut payload = Vec::with_capacity(1 + chunk.len());
            payload.push(CHANNEL_STDIN);
            payload.extend_from_slice(chunk);
            send_client_frame(&mut *guard, 0x2, &payload).await?;
        }
        Ok(())
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        let previous = {
            let mut state = self.stdin.lock().await;
            std::mem::replace(&mut *state, StdinState::Closed)
        };
        match previous {
            StdinState::Attached {
                writer,
                is_v5: true,
            } => {
                let mut guard = writer.lock().await;
                send_client_frame(&mut *guard, 0x2, &[CHANNEL_CLOSE, CHANNEL_STDIN]).await
            }
            StdinState::Attached { is_v5: false, .. } => Err(RuntimeError::Unsupported(
                "Kubernetes v4 attach stdin half-close",
            )),
            StdinState::Unsupported | StdinState::Closed => Ok(()),
        }
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        match self.stdout.lock().await.recv().await {
            Some(result) => result.map(Some),
            None => Ok(None),
        }
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.stderr.pop().await)
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        let grace = match signal {
            ProcessSignal::Terminate => self.termination_grace_seconds,
            ProcessSignal::Kill => {
                self.is_killed.store(true, Ordering::SeqCst);
                0
            }
            ProcessSignal::Interrupt => {
                return Err(RuntimeError::Unsupported("Kubernetes pod interrupt signal"));
            }
            ProcessSignal::Suspend | ProcessSignal::Resume => {
                return Err(RuntimeError::Unsupported(
                    "Kubernetes pod process suspension",
                ));
            }
        };
        let _ = self
            .client
            .delete_with_uid("pods", &self.pod_name, &self.pod_uid, Some(grace))
            .await?;
        Ok(())
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        let mut cached = self.exit.lock().await;
        if let Some(exit) = *cached {
            return Ok(exit);
        }
        loop {
            match self.client.get_pod(&self.pod_name).await? {
                Some(pod) if pod.metadata.uid == self.pod_uid => match inspect_pod_status(&pod)? {
                    ProcessInspection::Exited(exit) => {
                        *cached = Some(exit);
                        return Ok(exit);
                    }
                    ProcessInspection::Running | ProcessInspection::Missing => {}
                },
                None | Some(_) => {
                    let signal = if self.is_killed.load(Ordering::SeqCst) {
                        Some(9)
                    } else {
                        Some(15)
                    };
                    let exit = ProcessExit {
                        code: None,
                        signal,
                        is_success: false,
                    };
                    *cached = Some(exit);
                    return Ok(exit);
                }
            }
            tokio::time::sleep(self.poll_interval).await;
        }
    }
}
