use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{
    PersistedRuntimeIdentity, ProcessEndpoint, ProcessExit, ProcessSignal, RunningProcess,
    RuntimeError, RuntimeProcessId,
};

use crate::process::LibvirtProcess;
use crate::supervisor::{SupervisorRequest, encode_chunk, signal_name};

const STDIN_CHUNK_BYTES: usize = 32_768;
const WRITER_SIGNAL_TIMEOUT: Duration = Duration::from_secs(2);

#[async_trait]
impl RunningProcess for LibvirtProcess {
    fn id(&self) -> &RuntimeProcessId {
        &self.id
    }

    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        PersistedRuntimeIdentity::LibvirtDomain {
            domain_name: self.domain_name.clone(),
            domain_uuid: self.domain_uuid.to_string(),
            artifact_dir: self.artifact_dir.to_string_lossy().into_owned(),
            nwfilter_name: self.nwfilter_name.clone(),
        }
    }

    fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        let mut guard = self.writer.lock().await;
        let writer = guard
            .as_mut()
            .ok_or_else(|| RuntimeError::ProcessUnavailable(self.id.to_string()))?;
        for chunk in bytes.chunks(STDIN_CHUNK_BYTES) {
            let request = SupervisorRequest::Stdin {
                data_base64: encode_chunk(chunk),
            };
            writer.send_request(&request).await?;
        }
        Ok(())
    }

    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        let mut guard = self.writer.lock().await;
        if let Some(writer) = guard.as_mut() {
            writer.send_request(&SupervisorRequest::CloseStdin).await?;
        }
        Ok(())
    }

    async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.stdout_rx.lock().await.recv().await)
    }

    async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.stderr_rx.lock().await.recv().await)
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        let name = signal_name(signal)?;
        if signal == ProcessSignal::Kill {
            return self.virsh_action("destroy").await;
        }
        let sent = tokio::time::timeout(WRITER_SIGNAL_TIMEOUT, async {
            let mut guard = self.writer.lock().await;
            let writer = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::ProcessUnavailable(self.id.to_string()))?;
            writer
                .send_request(&SupervisorRequest::Signal {
                    signal: name.to_owned(),
                })
                .await
        })
        .await;
        if signal == ProcessSignal::Terminate {
            if matches!(sent, Ok(Ok(()))) {
                Ok(())
            } else {
                self.virsh_action("shutdown").await
            }
        } else {
            sent.map_err(|_| RuntimeError::Timeout("signal guest supervisor"))?
        }
    }

    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        let mut rx = self.exit_rx.clone();
        while rx.borrow().is_none() {
            if rx.changed().await.is_err() {
                break;
            }
        }
        Ok(rx.borrow().unwrap_or(ProcessExit {
            code: None,
            signal: None,
            is_success: false,
        }))
    }
}
