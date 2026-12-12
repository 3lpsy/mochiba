use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use orch_runtime::{ProcessSignal, PtySession, RuntimeError};
use tokio::io::WriteHalf;
use tokio::sync::{Mutex, mpsc};
use tokio::task::AbortHandle;

use crate::ws::{
    AsyncStream, AttachConnection, CHANNEL_ERROR, CHANNEL_RESIZE, CHANNEL_STDIN, CHANNEL_STDOUT,
    FrameReader, WsFrame, send_client_frame,
};

const PTY_OUTPUT_CAPACITY: usize = 64;
const PTY_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

type PtyWriter = Arc<Mutex<Option<WriteHalf<Box<dyn AsyncStream>>>>>;

/// Interactive `pods/exec` WebSocket PTY session supporting `CHANNEL_RESIZE` and `Interrupt`.
pub(crate) struct KubernetesPtySession {
    writer: PtyWriter,
    output: Mutex<mpsc::Receiver<Bytes>>,
    reader_abort: std::sync::Mutex<Option<AbortHandle>>,
    is_closed: AtomicBool,
}

impl KubernetesPtySession {
    pub(crate) async fn start(
        connection: AttachConnection,
        columns: u16,
        rows: u16,
    ) -> Result<Arc<Self>, RuntimeError> {
        let writer = Arc::new(Mutex::new(Some(connection.writer)));
        let (tx, rx) = mpsc::channel(PTY_OUTPUT_CAPACITY);
        let pong_writer = Arc::clone(&writer);
        let mut reader = connection.reader;
        let mut frames = FrameReader::new(connection.buffered);
        let task = tokio::spawn(async move {
            loop {
                match frames.next_frame(&mut reader).await {
                    Ok(Some(WsFrame::Binary(frame))) => {
                        let Some((&channel, payload)) = frame.split_first() else {
                            continue;
                        };
                        match channel {
                            CHANNEL_STDOUT if !payload.is_empty() => {
                                let data = frame.slice(1..);
                                if tx.send(data).await.is_err() {
                                    break;
                                }
                            }
                            CHANNEL_ERROR => break,
                            _ => {}
                        }
                    }
                    Ok(Some(WsFrame::Ping(payload))) => {
                        let mut guard = pong_writer.lock().await;
                        let Some(sink) = guard.as_mut() else { break };
                        if send_client_frame(sink, 0xa, &payload).await.is_err() {
                            break;
                        }
                    }
                    Ok(Some(WsFrame::Close) | None) | Err(_) => break,
                }
            }
        });
        let session = Arc::new(Self {
            writer,
            output: Mutex::new(rx),
            reader_abort: std::sync::Mutex::new(Some(task.abort_handle())),
            is_closed: AtomicBool::new(false),
        });
        session.resize(columns, rows).await?;
        Ok(session)
    }
}

impl Drop for KubernetesPtySession {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.reader_abort.lock()
            && let Some(handle) = guard.take()
        {
            handle.abort();
        }
    }
}

#[async_trait]
impl PtySession for KubernetesPtySession {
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
        let mut payload = Vec::with_capacity(1 + data.len());
        payload.push(CHANNEL_STDIN);
        payload.extend_from_slice(data);
        tokio::time::timeout(PTY_WRITE_TIMEOUT, async {
            let mut guard = self.writer.lock().await;
            let sink = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::ProcessUnavailable("Kubernetes PTY closed".into()))?;
            send_client_frame(sink, 0x2, &payload).await
        })
        .await
        .map_err(|_| RuntimeError::Timeout("write Kubernetes exec PTY"))?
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
        let json = format!("{{\"Width\":{columns},\"Height\":{rows}}}");
        let mut payload = Vec::with_capacity(1 + json.len());
        payload.push(CHANNEL_RESIZE);
        payload.extend_from_slice(json.as_bytes());
        tokio::time::timeout(PTY_WRITE_TIMEOUT, async {
            let mut guard = self.writer.lock().await;
            let Some(sink) = guard.as_mut() else {
                return Ok(());
            };
            send_client_frame(sink, 0x2, &payload).await
        })
        .await
        .map_err(|_| RuntimeError::Timeout("resize Kubernetes exec PTY"))?
    }

    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        match signal {
            ProcessSignal::Interrupt => self.write(&[0x03]).await,
            ProcessSignal::Terminate | ProcessSignal::Kill => self.close().await,
            ProcessSignal::Suspend | ProcessSignal::Resume => Err(RuntimeError::Unsupported(
                "Kubernetes exec PTY suspend/resume",
            )),
        }
    }

    async fn close(&self) -> Result<(), RuntimeError> {
        if !self.is_closed.swap(true, Ordering::SeqCst) {
            let _ = tokio::time::timeout(Duration::from_secs(2), async {
                let mut guard = self.writer.lock().await;
                if let Some(mut sink) = guard.take() {
                    let _ = send_client_frame(&mut sink, 0x8, &[]).await;
                }
            })
            .await;
            if let Ok(mut guard) = self.reader_abort.lock()
                && let Some(handle) = guard.take()
            {
                handle.abort();
            }
        }
        Ok(())
    }
}
