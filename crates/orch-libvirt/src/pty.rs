use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{ProcessSignal, PtySession, PtySpec, RuntimeError, RuntimeIdentity};
use tokio::sync::{Mutex, mpsc, oneshot};
use uuid::Uuid;

use crate::supervisor::{SupervisorRequest, SupervisorWriter, encode_chunk, signal_name};

pub(crate) const PTY_CHANNEL_CAPACITY: usize = 64;
const PTY_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const PTY_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) type PtyWaiters =
    Arc<Mutex<BTreeMap<String, oneshot::Sender<Result<(), RuntimeError>>>>>;
pub(crate) type PtyOutputs = Arc<Mutex<BTreeMap<String, mpsc::Sender<Bytes>>>>;

/// Guest PTY session multiplexed over the libvirt virtio-serial supervisor channel.
pub(crate) struct LibvirtPtySession {
    pty_id: String,
    writer: Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
    output: Mutex<mpsc::Receiver<Bytes>>,
    outputs: PtyOutputs,
    is_closed: AtomicBool,
}

impl LibvirtPtySession {
    pub(crate) async fn open(
        writer: Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
        waiters: PtyWaiters,
        outputs: PtyOutputs,
        spec: PtySpec,
    ) -> Result<Arc<Self>, RuntimeError> {
        spec.ensure_valid()?;
        let (uid, gid) = match spec.identity {
            RuntimeIdentity::Unix { uid, gid, .. } => (uid, gid),
            RuntimeIdentity::Current => {
                return Err(RuntimeError::invalid(
                    "pty.identity",
                    "libvirt PTY requires explicit Unix UID and GID",
                ));
            }
        };
        let working_directory = spec
            .working_directory
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("pty.working_directory", "must be UTF-8"))?
            .to_owned();
        let home_directory = spec
            .home_directory
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("pty.home_directory", "must be UTF-8"))?
            .to_owned();
        let pty_id = Uuid::now_v7().simple().to_string();
        let (out_tx, out_rx) = mpsc::channel(PTY_CHANNEL_CAPACITY);
        let (open_tx, open_rx) = oneshot::channel();
        outputs.lock().await.insert(pty_id.clone(), out_tx);
        waiters.lock().await.insert(pty_id.clone(), open_tx);

        let request = SupervisorRequest::PtyOpen {
            pty_id: pty_id.clone(),
            working_directory,
            home_directory,
            uid,
            gid,
            columns: spec.columns,
            rows: spec.rows,
            command: spec.command,
        };
        let send_res = tokio::time::timeout(PTY_WRITE_TIMEOUT, async {
            let mut guard = writer.lock().await;
            let sink = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::Backend("guest supervisor writer closed".into()))?;
            sink.send_request(&request).await
        })
        .await;
        if !matches!(send_res, Ok(Ok(()))) {
            waiters.lock().await.remove(&pty_id);
            outputs.lock().await.remove(&pty_id);
            return match send_res {
                Ok(Err(error)) => Err(error),
                Err(_) => Err(RuntimeError::Timeout("send libvirt PtyOpen")),
                Ok(Ok(())) => unreachable!(),
            };
        }

        let opened = tokio::time::timeout(PTY_HANDSHAKE_TIMEOUT, open_rx).await;
        match opened {
            Ok(Ok(Ok(()))) => Ok(Arc::new(Self {
                pty_id,
                writer,
                output: Mutex::new(out_rx),
                outputs,
                is_closed: AtomicBool::new(false),
            })),
            Ok(Ok(Err(error))) => {
                outputs.lock().await.remove(&pty_id);
                Err(error)
            }
            Ok(Err(_)) => {
                outputs.lock().await.remove(&pty_id);
                Err(RuntimeError::Backend(
                    "guest supervisor closed before PtyOpened".into(),
                ))
            }
            Err(_) => {
                waiters.lock().await.remove(&pty_id);
                outputs.lock().await.remove(&pty_id);
                Err(RuntimeError::Timeout("libvirt PtyOpened handshake"))
            }
        }
    }
}

#[async_trait]
impl PtySession for LibvirtPtySession {
    async fn read(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.output.lock().await.recv().await)
    }

    async fn write(&self, data: &[u8]) -> Result<(), RuntimeError> {
        if data.is_empty() || data.len() > 4_096 || self.is_closed.load(Ordering::SeqCst) {
            return Err(RuntimeError::invalid(
                "pty.input",
                "input chunk must be 1-4096 bytes on an open PTY",
            ));
        }
        let req = SupervisorRequest::PtyInput {
            pty_id: self.pty_id.clone(),
            data_base64: encode_chunk(data),
        };
        tokio::time::timeout(PTY_WRITE_TIMEOUT, async {
            let mut guard = self.writer.lock().await;
            let sink = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::Backend("guest supervisor writer closed".into()))?;
            sink.send_request(&req).await
        })
        .await
        .map_err(|_| RuntimeError::Timeout("write libvirt PTY input"))?
    }

    async fn resize(&self, columns: u16, rows: u16) -> Result<(), RuntimeError> {
        if columns == 0 || columns > 500 || rows == 0 || rows > 500 {
            return Err(RuntimeError::invalid(
                "pty.size",
                "columns and rows must be between 1 and 500",
            ));
        }
        if self.is_closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let req = SupervisorRequest::PtyResize {
            pty_id: self.pty_id.clone(),
            columns,
            rows,
        };
        tokio::time::timeout(PTY_WRITE_TIMEOUT, async {
            let mut guard = self.writer.lock().await;
            let sink = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::Backend("guest supervisor writer closed".into()))?;
            sink.send_request(&req).await
        })
        .await
        .map_err(|_| RuntimeError::Timeout("resize libvirt PTY"))?
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        if self.is_closed.load(Ordering::SeqCst) {
            return Ok(());
        }
        let sig = signal_name(signal)?.to_owned();
        let req = SupervisorRequest::PtySignal {
            pty_id: self.pty_id.clone(),
            signal: sig,
        };
        tokio::time::timeout(PTY_WRITE_TIMEOUT, async {
            let mut guard = self.writer.lock().await;
            let sink = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::Backend("guest supervisor writer closed".into()))?;
            sink.send_request(&req).await
        })
        .await
        .map_err(|_| RuntimeError::Timeout("signal libvirt PTY"))?
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        if !self.is_closed.swap(true, Ordering::SeqCst) {
            self.outputs.lock().await.remove(&self.pty_id);
            let req = SupervisorRequest::PtyClose {
                pty_id: self.pty_id.clone(),
            };
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let mut guard = self.writer.lock().await;
                if let Some(sink) = guard.as_mut() {
                    let _ = sink.send_request(&req).await;
                }
            })
            .await;
        }
        Ok(())
    }
}
