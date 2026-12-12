use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::RuntimeError;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use uuid::Uuid;
use zeroize::Zeroize;

use crate::supervisor::{
    MAX_SUPERVISOR_LINE_BYTES, SupervisorEvent, SupervisorRequest, decode_event, encode_request,
};

const CONNECT_RETRY_INTERVAL: Duration = Duration::from_millis(100);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const WRITE_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SupervisorEndpoint {
    VirtioSerial { socket_path: PathBuf },
    Vsock { cid: u32, port: u32 },
}

#[async_trait]
pub trait SupervisorWriter: Send + Sync {
    async fn send_request(&mut self, request: &SupervisorRequest) -> Result<(), RuntimeError>;
}

#[async_trait]
pub trait SupervisorReader: Send + Sync {
    async fn recv_event(&mut self) -> Result<Option<SupervisorEvent>, RuntimeError>;
}

pub struct SupervisorStream {
    pub writer: Box<dyn SupervisorWriter>,
    pub reader: Box<dyn SupervisorReader>,
}

/// Transport seam for connecting to the in-guest supervisor channel (virtio-serial or vsock).
#[async_trait]
pub trait SupervisorConnector: Send + Sync {
    fn is_vsock_supported(&self) -> bool {
        false
    }

    async fn connect(
        &self,
        endpoint: &SupervisorEndpoint,
        domain_uuid: Uuid,
    ) -> Result<SupervisorStream, RuntimeError>;
}

#[derive(Debug, Default)]
pub struct UnixSupervisorConnector;

#[async_trait]
impl SupervisorConnector for UnixSupervisorConnector {
    async fn connect(
        &self,
        endpoint: &SupervisorEndpoint,
        _domain_uuid: Uuid,
    ) -> Result<SupervisorStream, RuntimeError> {
        let SupervisorEndpoint::VirtioSerial { socket_path } = endpoint else {
            return Err(RuntimeError::Unsupported(
                "direct host vsock client transport is not enabled in this build",
            ));
        };
        let deadline = tokio::time::Instant::now() + CONNECT_TIMEOUT;
        let stream = loop {
            match UnixStream::connect(socket_path).await {
                Ok(stream) => break stream,
                Err(_) if tokio::time::Instant::now() < deadline => {
                    tokio::time::sleep(CONNECT_RETRY_INTERVAL).await;
                }
                Err(error) => {
                    return Err(RuntimeError::io(
                        "connect to libvirt guest supervisor socket",
                        error,
                    ));
                }
            }
        };
        let (read_half, write_half) = stream.into_split();
        Ok(SupervisorStream {
            writer: Box::new(UnixSupervisorWriter(write_half)),
            reader: Box::new(UnixSupervisorReader(BufReader::new(read_half))),
        })
    }
}

struct UnixSupervisorWriter(OwnedWriteHalf);

#[async_trait]
impl SupervisorWriter for UnixSupervisorWriter {
    async fn send_request(&mut self, request: &SupervisorRequest) -> Result<(), RuntimeError> {
        let mut frame = encode_request(request)?;
        let write_result = tokio::time::timeout(WRITE_TIMEOUT, async {
            self.0
                .write_all(&frame)
                .await
                .map_err(|error| RuntimeError::io("write guest supervisor frame", error))?;
            self.0
                .flush()
                .await
                .map_err(|error| RuntimeError::io("flush guest supervisor frame", error))
        })
        .await;
        frame.zeroize();
        write_result.map_err(|_| RuntimeError::Timeout("write guest supervisor frame"))?
    }
}

struct UnixSupervisorReader(BufReader<OwnedReadHalf>);

#[async_trait]
impl SupervisorReader for UnixSupervisorReader {
    async fn recv_event(&mut self) -> Result<Option<SupervisorEvent>, RuntimeError> {
        let limit = u64::try_from(MAX_SUPERVISOR_LINE_BYTES + 1).unwrap_or(u64::MAX);
        loop {
            let mut line = Vec::new();
            let count = (&mut self.0)
                .take(limit)
                .read_until(b'\n', &mut line)
                .await
                .map_err(|error| RuntimeError::io("read guest supervisor frame", error))?;
            if count == 0 {
                return Ok(None);
            }
            if line.len() > MAX_SUPERVISOR_LINE_BYTES {
                return Err(RuntimeError::OutputTooLarge);
            }
            while matches!(line.last(), Some(b'\n' | b'\r')) {
                line.pop();
            }
            if line.is_empty() {
                continue;
            }
            return decode_event(&line).map(Some);
        }
    }
}
