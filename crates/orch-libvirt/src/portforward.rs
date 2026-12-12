use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use orch_runtime::{ProcessEndpoint, PublishedPort, RuntimeError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Semaphore, mpsc, oneshot, watch};
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::supervisor::{SupervisorRequest, SupervisorWriter, encode_chunk};

const MAX_CONCURRENT_STREAMS: usize = 32;
pub(crate) const PORT_STREAM_CAPACITY: usize = 64;
const PORT_OPEN_TIMEOUT: Duration = Duration::from_secs(5);
const HALF_CLOSE_DRAIN_TIMEOUT: Duration = Duration::from_secs(5);
const PORT_CLOSE_TIMEOUT: Duration = Duration::from_secs(1);
const COPY_CHUNK_BYTES: usize = 16_384;

pub(crate) type PortWaiters =
    Arc<Mutex<BTreeMap<String, oneshot::Sender<Result<(), RuntimeError>>>>>;
pub(crate) type PortStreams = Arc<Mutex<BTreeMap<String, mpsc::Sender<Bytes>>>>;

/// Private `127.0.0.1:0` loopback listeners multiplexed over the libvirt supervisor channel.
pub(crate) struct LibvirtPortForwardManager {
    pub endpoints: Vec<ProcessEndpoint>,
    shutdown_tx: watch::Sender<bool>,
    listener_handles: std::sync::Mutex<Vec<AbortHandle>>,
    connection_handles: Arc<std::sync::Mutex<Vec<AbortHandle>>>,
}

impl LibvirtPortForwardManager {
    pub(crate) async fn start(
        ports: &[PublishedPort],
        writer: Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
        waiters: PortWaiters,
        streams: PortStreams,
    ) -> Result<Self, RuntimeError> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut endpoints = Vec::with_capacity(ports.len());
        let mut handles = Vec::with_capacity(ports.len());
        let connection_handles: Arc<std::sync::Mutex<Vec<AbortHandle>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS));

        for port in ports {
            let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                .await
                .map_err(|error| RuntimeError::io("bind libvirt loopback forwarder", error))?;
            let address = listener
                .local_addr()
                .map_err(|error| RuntimeError::io("inspect libvirt loopback forwarder", error))?;
            endpoints.push(ProcessEndpoint {
                name: port.name.clone(),
                address,
            });
            let writer = Arc::clone(&writer);
            let waiters = Arc::clone(&waiters);
            let streams = Arc::clone(&streams);
            let permits = Arc::clone(&permits);
            let conn_handles = Arc::clone(&connection_handles);
            let mut listener_shutdown = shutdown_rx.clone();
            let guest_port = port.container_port;
            let task = tokio::spawn(async move {
                loop {
                    let accepted = tokio::select! {
                        _ = listener_shutdown.changed() => break,
                        res = listener.accept() => res,
                    };
                    let Ok((tcp, _peer)) = accepted else { break };
                    let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                        drop(tcp);
                        continue;
                    };
                    let writer = Arc::clone(&writer);
                    let waiters = Arc::clone(&waiters);
                    let streams = Arc::clone(&streams);
                    let conn_shutdown = listener_shutdown.clone();
                    let conn = tokio::spawn(async move {
                        let _permit = permit;
                        let _ =
                            bridge_stream(guest_port, tcp, writer, waiters, streams, conn_shutdown)
                                .await;
                    });
                    if let Ok(mut guard) = conn_handles.lock() {
                        guard.retain(|handle| !handle.is_finished());
                        guard.push(conn.abort_handle());
                    }
                }
            });
            handles.push(task.abort_handle());
        }
        Ok(Self {
            endpoints,
            shutdown_tx,
            listener_handles: std::sync::Mutex::new(handles),
            connection_handles,
        })
    }

    pub(crate) fn abort(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut guard) = self.listener_handles.lock() {
            for handle in guard.drain(..) {
                handle.abort();
            }
        }
        if let Ok(mut guard) = self.connection_handles.lock() {
            for handle in guard.drain(..) {
                handle.abort();
            }
        }
    }
}

impl Drop for LibvirtPortForwardManager {
    fn drop(&mut self) {
        self.abort();
    }
}

async fn bridge_stream(
    guest_port: u16,
    tcp: TcpStream,
    writer: Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
    waiters: PortWaiters,
    streams: PortStreams,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), RuntimeError> {
    if *shutdown_rx.borrow() {
        return Ok(());
    }
    let stream_id = Uuid::now_v7().simple().to_string();
    let (tx, mut rx) = mpsc::channel(PORT_STREAM_CAPACITY);
    let (open_tx, open_rx) = oneshot::channel();
    streams.lock().await.insert(stream_id.clone(), tx);
    waiters.lock().await.insert(stream_id.clone(), open_tx);

    let opened =
        open_guest_stream(guest_port, &stream_id, &writer, open_rx, &mut shutdown_rx).await;
    if !opened {
        waiters.lock().await.remove(&stream_id);
        streams.lock().await.remove(&stream_id);
        return Ok(());
    }

    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let sid_tx = stream_id.clone();
    let writer_tx = Arc::clone(&writer);
    let tcp_to_guest = async move {
        let mut buf = vec![0u8; COPY_CHUNK_BYTES];
        while let Ok(n) = tcp_read.read(&mut buf).await {
            if n == 0 {
                break;
            }
            let req = SupervisorRequest::PortData {
                stream_id: sid_tx.clone(),
                data_base64: encode_chunk(&buf[..n]),
            };
            let mut guard = writer_tx.lock().await;
            let Some(sink) = guard.as_mut() else { break };
            if sink.send_request(&req).await.is_err() {
                break;
            }
        }
    };

    let guest_to_tcp = async move {
        while let Some(chunk) = rx.recv().await {
            if tcp_write.write_all(&chunk).await.is_err() {
                break;
            }
            if tcp_write.flush().await.is_err() {
                break;
            }
        }
        let _ = tcp_write.shutdown().await;
    };

    tokio::pin!(tcp_to_guest);
    tokio::pin!(guest_to_tcp);

    // Exit promptly on shutdown or guest close; bound wait after client write-EOF.
    tokio::select! {
        _ = shutdown_rx.changed() => {}
        () = &mut guest_to_tcp => {}
        () = &mut tcp_to_guest => {
            tokio::select! {
                _ = shutdown_rx.changed() => {}
                _ = tokio::time::timeout(HALF_CLOSE_DRAIN_TIMEOUT, &mut guest_to_tcp) => {}
            }
        }
    }

    streams.lock().await.remove(&stream_id);
    if !*shutdown_rx.borrow() {
        let _ = tokio::time::timeout(PORT_CLOSE_TIMEOUT, async {
            let mut guard = writer.lock().await;
            if let Some(sink) = guard.as_mut() {
                let _ = sink
                    .send_request(&SupervisorRequest::PortClose {
                        stream_id: stream_id.clone(),
                    })
                    .await;
            }
        })
        .await;
    }
    Ok(())
}

async fn open_guest_stream(
    guest_port: u16,
    stream_id: &str,
    writer: &Arc<Mutex<Option<Box<dyn SupervisorWriter>>>>,
    open_rx: oneshot::Receiver<Result<(), RuntimeError>>,
    shutdown_rx: &mut watch::Receiver<bool>,
) -> bool {
    let send_open = tokio::select! {
        _ = shutdown_rx.changed() => return false,
        res = tokio::time::timeout(PORT_OPEN_TIMEOUT, async {
            let mut guard = writer.lock().await;
            let sink = guard
                .as_mut()
                .ok_or_else(|| RuntimeError::Backend("supervisor writer closed".into()))?;
            sink.send_request(&SupervisorRequest::PortOpen {
                stream_id: stream_id.to_owned(),
                port: guest_port,
            })
            .await
        }) => res,
    };
    if !matches!(send_open, Ok(Ok(()))) {
        return false;
    }
    let ack = tokio::select! {
        _ = shutdown_rx.changed() => return false,
        res = tokio::time::timeout(PORT_OPEN_TIMEOUT, open_rx) => res,
    };
    matches!(ack, Ok(Ok(Ok(()))))
}
