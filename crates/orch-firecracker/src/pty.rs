use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use bytes::Bytes;
use orch_runtime::{ProcessSignal, PtySession, PtySpec, RuntimeError, RuntimeIdentity};
use tokio::sync::{Mutex, mpsc};
use tokio::time::timeout;
use uuid::Uuid;

use crate::jail::path_str;
use crate::vsock::{SupervisorClient, SupervisorRequest, SupervisorSignal};

const PTY_OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const PTY_WRITE_CHUNK: usize = 4_096;

/// Guest PTY session multiplexed over the Firecracker vsock supervisor stream using base64 frames.
pub(crate) struct FirecrackerPtySession {
    pty_id: String,
    supervisor: Arc<SupervisorClient>,
    output_rx: Mutex<mpsc::Receiver<Bytes>>,
}

impl FirecrackerPtySession {
    pub(crate) async fn open(
        supervisor: Arc<SupervisorClient>,
        spec: &PtySpec,
    ) -> Result<Arc<Self>, RuntimeError> {
        spec.ensure_valid()?;
        let pty_id = format!("pty-{}", Uuid::now_v7().simple());
        let (uid, gid) = match spec.identity {
            RuntimeIdentity::Current => (None, None),
            RuntimeIdentity::Unix { uid, gid, .. } => (Some(uid), Some(gid)),
        };
        let request = SupervisorRequest::PtyOpen {
            pty_id: pty_id.clone(),
            working_directory: path_str(&spec.working_directory, "working_directory")?.to_owned(),
            home_directory: path_str(&spec.home_directory, "home_directory")?.to_owned(),
            columns: spec.columns,
            rows: spec.rows,
            uid,
            gid,
            command: spec.command.clone(),
        };
        let (open_rx, output_rx) = supervisor.register_pty(pty_id.clone());
        if let Err(error) = supervisor.send(&request).await {
            supervisor.unregister_pty(&pty_id);
            return Err(error);
        }
        match timeout(PTY_OPEN_TIMEOUT, open_rx).await {
            Ok(Ok(Ok(()))) => Ok(Arc::new(Self {
                pty_id,
                supervisor,
                output_rx: Mutex::new(output_rx),
            })),
            Ok(Ok(Err(message))) => {
                supervisor.unregister_pty(&pty_id);
                Err(RuntimeError::Backend(format!(
                    "Firecracker guest PTY failed to open: {message}"
                )))
            }
            Ok(Err(_)) => {
                supervisor.unregister_pty(&pty_id);
                Err(RuntimeError::ProcessUnavailable(
                    "Firecracker guest supervisor closed while opening PTY".into(),
                ))
            }
            Err(_) => {
                supervisor.unregister_pty(&pty_id);
                let _ = supervisor
                    .send(&SupervisorRequest::PtyClose {
                        pty_id: pty_id.clone(),
                    })
                    .await;
                Err(RuntimeError::Timeout("open Firecracker guest PTY"))
            }
        }
    }
}

impl Drop for FirecrackerPtySession {
    fn drop(&mut self) {
        self.supervisor.unregister_pty(&self.pty_id);
    }
}

#[async_trait]
impl PtySession for FirecrackerPtySession {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.output_rx.lock().await.recv().await)
    }

    async fn write(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        for chunk in bytes.chunks(PTY_WRITE_CHUNK) {
            self.supervisor
                .send(&SupervisorRequest::PtyInput {
                    pty_id: self.pty_id.clone(),
                    data_base64: BASE64.encode(chunk),
                })
                .await?;
        }
        Ok(())
    }

    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError> {
        if !(1..=500).contains(&columns) || !(1..=500).contains(&rows) {
            return Err(RuntimeError::invalid(
                "pty.size",
                "columns and rows must be between 1 and 500",
            ));
        }
        self.supervisor
            .send(&SupervisorRequest::PtyResize {
                pty_id: self.pty_id.clone(),
                columns,
                rows,
            })
            .await
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        let mapped = SupervisorSignal::try_from(signal)?;
        self.supervisor
            .send(&SupervisorRequest::PtySignal {
                pty_id: self.pty_id.clone(),
                signal: mapped,
            })
            .await
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        self.supervisor.unregister_pty(&self.pty_id);
        let _ = self
            .supervisor
            .send(&SupervisorRequest::PtyClose {
                pty_id: self.pty_id.clone(),
            })
            .await;
        Ok(())
    }
}
