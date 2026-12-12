use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use orch_runtime::{ProcessEndpoint, PublishedPort, RuntimeError};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream, UnixStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::{AbortHandle, JoinHandle};
use tokio::time::timeout;

use crate::vsock::read_bounded_line;

const MAX_CONCURRENT_STREAMS: usize = 32;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_HANDSHAKE_LINE: usize = 256;

#[derive(Serialize)]
struct PortForwardRequest {
    port: u16,
}

#[derive(Deserialize)]
struct PortForwardAck {
    ok: bool,
}

/// Manages private `127.0.0.1:0` listeners forwarding raw streams over dedicated vsock port `5201`.
pub(crate) struct FirecrackerPortForwardManager {
    endpoints: Vec<ProcessEndpoint>,
    shutdown_tx: watch::Sender<bool>,
    tasks: Vec<JoinHandle<()>>,
    connection_handles: Arc<std::sync::Mutex<Vec<AbortHandle>>>,
}

impl FirecrackerPortForwardManager {
    pub(crate) async fn start(
        vsock_uds_host: PathBuf,
        port_forward_port: u32,
        published_ports: &[PublishedPort],
    ) -> Result<Self, RuntimeError> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS));
        let connection_handles: Arc<std::sync::Mutex<Vec<AbortHandle>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut endpoints = Vec::with_capacity(published_ports.len());
        let mut tasks = Vec::with_capacity(published_ports.len());

        for port in published_ports {
            let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                .await
                .map_err(|error| RuntimeError::io("bind Firecracker loopback forwarder", error))?;
            let address = listener.local_addr().map_err(|error| {
                RuntimeError::io("inspect Firecracker forwarder address", error)
            })?;
            endpoints.push(ProcessEndpoint {
                name: port.name.clone(),
                address,
            });
            let uds = vsock_uds_host.clone();
            let guest_port = port.container_port;
            let permits = Arc::clone(&permits);
            let conn_handles = Arc::clone(&connection_handles);
            let mut rx = shutdown_rx.clone();
            let task = tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = rx.changed() => break,
                        accepted = listener.accept() => {
                            let Ok((tcp, _)) = accepted else { break };
                            let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                                drop(tcp);
                                continue;
                            };
                            let uds = uds.clone();
                            let conn_shutdown = rx.clone();
                            let conn = tokio::spawn(async move {
                                let _permit = permit;
                                let _ = proxy_vsock_stream(
                                    tcp,
                                    &uds,
                                    port_forward_port,
                                    guest_port,
                                    conn_shutdown,
                                )
                                .await;
                            });
                            if let Ok(mut guard) = conn_handles.lock() {
                                guard.retain(|handle| !handle.is_finished());
                                guard.push(conn.abort_handle());
                            }
                        }
                    }
                }
            });
            tasks.push(task);
        }

        Ok(Self {
            endpoints,
            shutdown_tx,
            tasks,
            connection_handles,
        })
    }

    pub(crate) fn endpoints(&self) -> &[ProcessEndpoint] {
        &self.endpoints
    }

    pub(crate) fn shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
        for task in &self.tasks {
            task.abort();
        }
        if let Ok(mut guard) = self.connection_handles.lock() {
            for handle in guard.drain(..) {
                handle.abort();
            }
        }
    }
}

impl Drop for FirecrackerPortForwardManager {
    fn drop(&mut self) {
        self.shutdown();
    }
}

async fn proxy_vsock_stream(
    mut tcp: TcpStream,
    uds_path: &Path,
    port_forward_port: u32,
    guest_port: u16,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), RuntimeError> {
    if *shutdown_rx.borrow() {
        return Ok(());
    }
    let mut vsock_stream = tokio::select! {
        _ = shutdown_rx.changed() => return Ok(()),
        res = connect_and_handshake(&mut tcp, uds_path, port_forward_port, guest_port) => res?,
    };
    tokio::select! {
        _ = shutdown_rx.changed() => {}
        _ = tokio::io::copy_bidirectional(&mut tcp, &mut vsock_stream) => {}
    }
    Ok(())
}

async fn connect_and_handshake(
    tcp: &mut TcpStream,
    uds_path: &Path,
    port_forward_port: u32,
    guest_port: u16,
) -> Result<UnixStream, RuntimeError> {
    let stream = timeout(HANDSHAKE_TIMEOUT, UnixStream::connect(uds_path))
        .await
        .map_err(|_| RuntimeError::Timeout("connect Firecracker vsock port-forwarder"))?
        .map_err(|error| RuntimeError::io("connect Firecracker vsock port-forwarder", error))?;
    let mut buffered = BufReader::new(stream);

    // Complete Firecracker host vsock CONNECT handshake on dedicated port-forward port.
    let connect_line = format!("CONNECT {port_forward_port}\n");
    timeout(
        HANDSHAKE_TIMEOUT,
        buffered.get_mut().write_all(connect_line.as_bytes()),
    )
    .await
    .map_err(|_| RuntimeError::Timeout("write vsock port-forward CONNECT"))?
    .map_err(|error| RuntimeError::io("write vsock port-forward CONNECT", error))?;

    let mut line = Vec::new();
    let count = timeout(
        HANDSHAKE_TIMEOUT,
        read_bounded_line(&mut buffered, &mut line, MAX_HANDSHAKE_LINE),
    )
    .await
    .map_err(|_| RuntimeError::Timeout("read vsock port-forward OK"))??;
    if count == 0 || !line.starts_with(b"OK ") {
        return Err(RuntimeError::Backend(
            "Firecracker vsock port-forward handshake rejected".to_owned(),
        ));
    }

    // Send 1-line JSON target port request and wait for {"ok":true}\n acknowledgement.
    let mut header = serde_json::to_vec(&PortForwardRequest { port: guest_port })
        .map_err(|e| RuntimeError::Backend(format!("serialize port-forward header failed: {e}")))?;
    header.push(b'\n');
    timeout(HANDSHAKE_TIMEOUT, buffered.get_mut().write_all(&header))
        .await
        .map_err(|_| RuntimeError::Timeout("write vsock port-forward target"))?
        .map_err(|error| RuntimeError::io("write vsock port-forward target", error))?;

    line.clear();
    let ack_len = timeout(
        HANDSHAKE_TIMEOUT,
        read_bounded_line(&mut buffered, &mut line, MAX_HANDSHAKE_LINE),
    )
    .await
    .map_err(|_| RuntimeError::Timeout("read vsock port-forward ack"))??;
    if ack_len == 0 {
        return Err(RuntimeError::Backend(
            "Firecracker vsock port-forward closed before ack".to_owned(),
        ));
    }
    let ack: PortForwardAck = serde_json::from_slice(&line)
        .map_err(|_| RuntimeError::Backend("invalid Firecracker port-forward ack".to_owned()))?;
    if !ack.ok {
        return Err(RuntimeError::Backend(
            "guest refused Firecracker port-forward connection".to_owned(),
        ));
    }

    // Flush any bytes already buffered past the ack newline before raw bidirectional copy.
    let leftover = buffered.buffer().to_vec();
    let vsock_stream = buffered.into_inner();
    if !leftover.is_empty() {
        tcp.write_all(&leftover)
            .await
            .map_err(|error| RuntimeError::io("forward buffered vsock bytes", error))?;
    }
    Ok(vsock_stream)
}
