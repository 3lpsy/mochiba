use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use bytes::Bytes;
use orch_runtime::{ProcessExit, ProcessSignal, RuntimeError};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::protocol::{SupervisorRequest, SupervisorSignal};
use super::reader::{MAX_FRAME_BYTES, PtyChannelEntry, PtyMap, read_bounded_line, run_reader_loop};

const MAX_HANDSHAKE_BYTES: usize = 256;
const STREAM_CHANNEL_CAPACITY: usize = 64;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) enum SupervisorConnectError {
    /// Transient UDS/handshake failure while the guest kernel/supervisor is still booting.
    Transient(String),
    Fatal(RuntimeError),
}

impl SupervisorConnectError {
    pub(crate) fn into_runtime_error(self) -> RuntimeError {
        match self {
            Self::Transient(message) => RuntimeError::Backend(message),
            Self::Fatal(error) => error,
        }
    }
}

/// Connected Firecracker vsock client with a single demultiplexing reader task.
pub struct SupervisorClient {
    writer: Mutex<Option<OwnedWriteHalf>>,
    stdout_rx: Mutex<mpsc::Receiver<Bytes>>,
    stderr_rx: Mutex<mpsc::Receiver<Bytes>>,
    exit_rx: watch::Receiver<Option<Result<ProcessExit, String>>>,
    ptys: PtyMap,
    reader_task: JoinHandle<()>,
}

impl Drop for SupervisorClient {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

impl SupervisorClient {
    /// Connect to Firecracker's host vsock UDS, completing `CONNECT <port>\n` -> `OK <host_port>\n`.
    pub async fn connect(
        uds_path: &Path,
        guest_port: u32,
        connect_timeout: Duration,
    ) -> Result<Self, RuntimeError> {
        Self::try_connect(uds_path, guest_port, connect_timeout)
            .await
            .map_err(SupervisorConnectError::into_runtime_error)
    }

    pub(crate) async fn try_connect(
        uds_path: &Path,
        guest_port: u32,
        connect_timeout: Duration,
    ) -> Result<Self, SupervisorConnectError> {
        let stream = timeout(connect_timeout, UnixStream::connect(uds_path))
            .await
            .map_err(|_| {
                SupervisorConnectError::Transient(
                    "connect to Firecracker vsock UDS timed out".into(),
                )
            })?
            .map_err(|error| {
                SupervisorConnectError::Transient(format!(
                    "connect to Firecracker vsock UDS failed: {error}"
                ))
            })?;

        let (read_half, mut write_half) = stream.into_split();
        let handshake = format!("CONNECT {guest_port}\n");
        let step_timeout = connect_timeout.min(HANDSHAKE_TIMEOUT);
        timeout(step_timeout, write_half.write_all(handshake.as_bytes()))
            .await
            .map_err(|_| {
                SupervisorConnectError::Transient(
                    "write Firecracker vsock CONNECT timed out".into(),
                )
            })?
            .map_err(|error| {
                SupervisorConnectError::Transient(format!(
                    "write Firecracker vsock CONNECT failed: {error}"
                ))
            })?;

        let mut reader = BufReader::new(read_half);
        let mut response = Vec::new();
        let read_len = timeout(
            step_timeout,
            read_bounded_line(&mut reader, &mut response, MAX_HANDSHAKE_BYTES),
        )
        .await
        .map_err(|_| {
            SupervisorConnectError::Transient("read Firecracker vsock OK timed out".into())
        })?
        .map_err(|error| match error {
            RuntimeError::OutputTooLarge => SupervisorConnectError::Fatal(error),
            other => SupervisorConnectError::Transient(other.to_string()),
        })?;

        if read_len == 0 || !response.starts_with(b"OK ") {
            return Err(SupervisorConnectError::Transient(
                "Firecracker vsock host handshake was rejected".to_owned(),
            ));
        }

        let (stdout_tx, stdout_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let (stderr_tx, stderr_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        let (exit_tx, exit_rx) = watch::channel(None);
        let ptys: PtyMap = Arc::new(StdMutex::new(BTreeMap::new()));
        let reader_task = tokio::spawn(run_reader_loop(
            reader,
            stdout_tx,
            stderr_tx,
            exit_tx,
            Arc::clone(&ptys),
        ));

        Ok(Self {
            writer: Mutex::new(Some(write_half)),
            stdout_rx: Mutex::new(stdout_rx),
            stderr_rx: Mutex::new(stderr_rx),
            exit_rx,
            ptys,
            reader_task,
        })
    }

    pub async fn send(&self, request: &SupervisorRequest) -> Result<(), RuntimeError> {
        let mut line = serde_json::to_vec(request).map_err(|error| {
            RuntimeError::Backend(format!("failed to serialize supervisor request: {error}"))
        })?;
        if line.len() > MAX_FRAME_BYTES {
            return Err(RuntimeError::OutputTooLarge);
        }
        line.push(b'\n');
        let mut writer = self.writer.lock().await;
        let stream = writer
            .as_mut()
            .ok_or_else(|| RuntimeError::ProcessUnavailable("guest supervisor closed".into()))?;
        stream
            .write_all(&line)
            .await
            .map_err(|error| RuntimeError::io("write Firecracker vsock request", error))?;
        stream
            .flush()
            .await
            .map_err(|error| RuntimeError::io("flush Firecracker vsock request", error))
    }

    pub async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        for chunk in bytes.chunks(32 * 1024) {
            self.send(&SupervisorRequest::Stdin {
                data: chunk.to_vec(),
            })
            .await?;
        }
        Ok(())
    }

    pub async fn close_stdin(&self) -> Result<(), RuntimeError> {
        if self.writer.lock().await.is_some() {
            let _ = self.send(&SupervisorRequest::CloseStdin).await;
        }
        Ok(())
    }

    pub async fn send_signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        let mapped = SupervisorSignal::try_from(signal)?;
        self.send(&SupervisorRequest::Signal { signal: mapped })
            .await
    }

    pub async fn read_stdout(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.stdout_rx.lock().await.recv().await)
    }

    pub async fn read_stderr(&self) -> Result<Option<Bytes>, RuntimeError> {
        Ok(self.stderr_rx.lock().await.recv().await)
    }

    pub async fn wait_exit(&self) -> Result<Option<ProcessExit>, RuntimeError> {
        let mut rx = self.exit_rx.clone();
        loop {
            if let Some(outcome) = rx.borrow().clone() {
                return outcome.map(Some).map_err(RuntimeError::Backend);
            }
            if rx.changed().await.is_err() {
                return match rx.borrow().clone() {
                    Some(outcome) => outcome.map(Some).map_err(RuntimeError::Backend),
                    None => Ok(None),
                };
            }
        }
    }

    pub fn cached_exit(&self) -> Option<ProcessExit> {
        self.exit_rx
            .borrow()
            .as_ref()
            .and_then(|res| res.as_ref().ok().copied())
    }

    pub async fn close_writer(&self) {
        if let Some(mut writer) = self.writer.lock().await.take() {
            let _ = writer.shutdown().await;
        }
    }

    pub(crate) fn register_pty(
        &self,
        pty_id: String,
    ) -> (oneshot::Receiver<Result<(), String>>, mpsc::Receiver<Bytes>) {
        let (open_tx, open_rx) = oneshot::channel();
        let (output_tx, output_rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
        if let Ok(mut map) = self.ptys.lock() {
            map.insert(
                pty_id,
                PtyChannelEntry {
                    open_tx: Some(open_tx),
                    output_tx,
                },
            );
        }
        (open_rx, output_rx)
    }

    pub(crate) fn unregister_pty(&self, pty_id: &str) {
        if let Ok(mut map) = self.ptys.lock() {
            map.remove(pty_id);
        }
    }
}
