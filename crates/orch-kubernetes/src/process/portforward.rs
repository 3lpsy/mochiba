use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use orch_runtime::{ProcessEndpoint, PublishedPort, RuntimeError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::AbortHandle;

use crate::client::K8sClient;
use crate::ws::{AttachAttempt, FrameReader, WsFrame, connect_portforward, send_client_frame};

const MAX_CONCURRENT_PORT_FORWARDS: usize = 32;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const PF_DATA_CHANNEL: u8 = 0;
const PF_ERROR_CHANNEL: u8 = 1;
const COPY_CHUNK_BYTES: usize = 16_384;

/// Manages private `127.0.0.1:0` loopback listeners bridged to `pods/portforward` `WebSockets`.
pub(crate) struct PortForwardManager {
    pub endpoints: Vec<ProcessEndpoint>,
    shutdown_tx: watch::Sender<bool>,
    listener_handles: std::sync::Mutex<Vec<AbortHandle>>,
    connection_handles: Arc<std::sync::Mutex<Vec<AbortHandle>>>,
}

impl PortForwardManager {
    pub(crate) async fn start(
        client: K8sClient,
        pod_name: String,
        ports: &[PublishedPort],
    ) -> Result<Self, RuntimeError> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let mut endpoints = Vec::with_capacity(ports.len());
        let mut handles = Vec::with_capacity(ports.len());
        let connection_handles: Arc<std::sync::Mutex<Vec<AbortHandle>>> =
            Arc::new(std::sync::Mutex::new(Vec::new()));
        let permits = Arc::new(Semaphore::new(MAX_CONCURRENT_PORT_FORWARDS));
        for port in ports {
            let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0))
                .await
                .map_err(|error| RuntimeError::io("bind loopback portforward listener", error))?;
            let address = listener
                .local_addr()
                .map_err(|error| RuntimeError::io("inspect loopback portforward addr", error))?;
            endpoints.push(ProcessEndpoint {
                name: port.name.clone(),
                address,
            });
            let client = client.clone();
            let pod_name = pod_name.clone();
            let container_port = port.container_port;
            let permits = Arc::clone(&permits);
            let conn_handles = Arc::clone(&connection_handles);
            let mut listener_shutdown = shutdown_rx.clone();
            let task = tokio::spawn(async move {
                loop {
                    let accepted = tokio::select! {
                        _ = listener_shutdown.changed() => break,
                        res = listener.accept() => res,
                    };
                    let Ok((stream, _peer)) = accepted else { break };
                    let Ok(permit) = Arc::clone(&permits).try_acquire_owned() else {
                        drop(stream);
                        continue;
                    };
                    let client = client.clone();
                    let pod_name = pod_name.clone();
                    let conn_shutdown = listener_shutdown.clone();
                    let conn = tokio::spawn(async move {
                        let _permit = permit;
                        let _ = bridge_connection(
                            client,
                            &pod_name,
                            container_port,
                            stream,
                            conn_shutdown,
                        )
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

impl Drop for PortForwardManager {
    fn drop(&mut self) {
        self.abort();
    }
}

#[allow(clippy::too_many_lines)]
async fn bridge_connection(
    client: K8sClient,
    pod_name: &str,
    container_port: u16,
    tcp: TcpStream,
    mut shutdown_rx: watch::Receiver<bool>,
) -> Result<(), RuntimeError> {
    if *shutdown_rx.borrow() {
        return Ok(());
    }
    let token = client.read_bearer_token().await?;
    let attempt = tokio::select! {
        _ = shutdown_rx.changed() => return Ok(()),
        res = tokio::time::timeout(
            HANDSHAKE_TIMEOUT,
            connect_portforward(
                client.api_url(),
                client.tls_config(),
                client.namespace(),
                pod_name,
                container_port,
                token.expose_secret(),
            ),
        ) => res.map_err(|_| RuntimeError::Timeout("connect Kubernetes portforward"))??,
    };
    let AttachAttempt::Connected(conn) = attempt else {
        return Err(RuntimeError::Unsupported("Kubernetes pod portforward"));
    };
    let (mut tcp_read, mut tcp_write) = tcp.into_split();
    let mut ws_reader = conn.reader;
    let ws_writer = Arc::new(tokio::sync::Mutex::new(conn.writer));
    let mut frames = FrameReader::new(conn.buffered);
    let expected_header = container_port.to_le_bytes();

    // Pump WS -> TCP and TCP -> WS concurrently, validating the 2-byte LE port header on channel 0.
    let writer_for_pong = Arc::clone(&ws_writer);
    let ws_to_tcp = async move {
        let mut saw_data_header = false;
        let mut saw_error_header = false;
        loop {
            match frames.next_frame(&mut ws_reader).await? {
                Some(WsFrame::Binary(frame)) => {
                    let Some((&channel, payload)) = frame.split_first() else {
                        continue;
                    };
                    match channel {
                        PF_DATA_CHANNEL => {
                            let body = if saw_data_header {
                                payload
                            } else {
                                if payload.len() < 2 || payload[..2] != expected_header {
                                    return Err(RuntimeError::Backend(
                                        "Kubernetes portforward returned mismatched port header"
                                            .into(),
                                    ));
                                }
                                saw_data_header = true;
                                &payload[2..]
                            };
                            if !body.is_empty() {
                                tcp_write.write_all(body).await.map_err(|error| {
                                    RuntimeError::io("write portforward TCP", error)
                                })?;
                                tcp_write.flush().await.map_err(|error| {
                                    RuntimeError::io("flush portforward TCP", error)
                                })?;
                            }
                        }
                        PF_ERROR_CHANNEL => {
                            if !saw_error_header {
                                saw_error_header = true;
                                if payload.len() > 2 {
                                    break;
                                }
                            } else if !payload.is_empty() {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                Some(WsFrame::Ping(payload)) => {
                    let mut guard = writer_for_pong.lock().await;
                    send_client_frame(&mut *guard, 0xa, &payload).await?;
                }
                Some(WsFrame::Close) | None => break,
            }
        }
        let _ = tcp_write.shutdown().await;
        Ok::<(), RuntimeError>(())
    };

    let tcp_to_ws = async move {
        let mut buf = vec![0u8; COPY_CHUNK_BYTES];
        loop {
            let n = tcp_read
                .read(&mut buf)
                .await
                .map_err(|error| RuntimeError::io("read portforward TCP", error))?;
            if n == 0 {
                // Keep the WebSocket open so the pod can finish writing its response on half-close.
                break;
            }
            let mut frame = Vec::with_capacity(1 + n);
            frame.push(PF_DATA_CHANNEL);
            frame.extend_from_slice(&buf[..n]);
            let mut guard = ws_writer.lock().await;
            send_client_frame(&mut *guard, 0x2, &frame).await?;
        }
        Ok::<(), RuntimeError>(())
    };

    tokio::pin!(ws_to_tcp);
    tokio::pin!(tcp_to_ws);
    tokio::select! {
        _ = shutdown_rx.changed() => {}
        _ = &mut ws_to_tcp => {}
        res = &mut tcp_to_ws => {
            if res.is_ok() {
                tokio::select! {
                    _ = shutdown_rx.changed() => {}
                    _ = &mut ws_to_tcp => {}
                }
            }
        }
    }
    Ok(())
}
