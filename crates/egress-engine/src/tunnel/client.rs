use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};

use tokio::net::TcpListener;
use tokio::sync::{Mutex, Notify, mpsc};
use tokio_util::sync::CancellationToken;

use super::client_loops::{
    spawn_http_forwarder_loop, spawn_raw_tcp_forwarder_loop, spawn_socks5_forwarder_loop,
    spawn_unix_agent_forwarder_loop,
};
use super::mux::{
    INITIAL_STREAM_WINDOW, MAX_CONCURRENT_STREAMS, MuxStreamEntry, PER_STREAM_QUEUE_CAPACITY,
    TunnelStreamIo,
};
use crate::local_listeners::{bind_hardened_unix_socket, ensure_valid_bind_address};
use crate::{
    EgressError, ForwarderConfig, ForwarderEndpoints, TunnelFrame, TunnelFrameKind, TunnelProtocol,
};

pub(super) type StreamMap = Arc<Mutex<HashMap<u64, MuxStreamEntry>>>;

/// Starts local HTTP, optional SOCKS5, optional SSH agent Unix, and optional TCP tunnel listeners.
#[allow(clippy::too_many_lines)]
pub async fn start_forwarder(
    config: ForwarderConfig,
    ssh_tcp_targets: Vec<(String, u16)>,
    outgoing: mpsc::Sender<TunnelFrame>,
    mut incoming: mpsc::Receiver<TunnelFrame>,
) -> Result<
    (
        ForwarderEndpoints,
        Vec<(String, u16, SocketAddr)>,
        CancellationToken,
    ),
    EgressError,
> {
    ensure_valid_bind_address(config.bind_address)?;
    let cancel = CancellationToken::new();
    let streams: StreamMap = Arc::new(Mutex::new(HashMap::new()));
    let next_stream_id = Arc::new(AtomicU64::new(1));
    let session_id_str = config.session_id.to_string();

    // Non-blocking demux loop routing incoming Gatehouse TunnelFrames to local streams.
    let (demux_streams, demux_out, demux_cancel) =
        (Arc::clone(&streams), outgoing.clone(), cancel.clone());
    tokio::spawn(async move {
        loop {
            let mut frame = tokio::select! {
                () = demux_cancel.cancelled() => break,
                maybe = incoming.recv() => match maybe {
                    Some(f) => f,
                    None => break,
                },
            };
            let sid = frame.stream_id;
            match frame.kind {
                TunnelFrameKind::Data => {
                    let mut map = demux_streams.lock().await;
                    let overflow = if let Some(entry) = map.get(&sid) {
                        match &entry.data_tx {
                            Some(tx) => tx.try_send(std::mem::take(&mut frame.payload)).is_err(),
                            None => false,
                        }
                    } else {
                        false
                    };
                    if overflow && let Some(mut entry) = map.remove(&sid) {
                        entry.mark_peer_closed();
                        let _ = demux_out.try_send(TunnelFrame {
                            stream_id: sid,
                            session_id: std::mem::take(&mut frame.session_id),
                            kind: TunnelFrameKind::Close,
                            protocol: frame.protocol,
                            target_host: String::new(),
                            target_port: 0,
                            window_delta: 0,
                            error_message: "stream receive queue full".into(),
                            payload: Vec::new(),
                        });
                    }
                }
                TunnelFrameKind::WindowUpdate => {
                    let map = demux_streams.lock().await;
                    if let Some(entry) = map.get(&sid) {
                        entry.add_send_window(frame.window_delta);
                    }
                }
                TunnelFrameKind::Fin => {
                    let mut map = demux_streams.lock().await;
                    if let Some(entry) = map.get_mut(&sid) {
                        entry.data_tx = None;
                    }
                }
                TunnelFrameKind::Close | TunnelFrameKind::Error => {
                    if let Some(mut entry) = demux_streams.lock().await.remove(&sid) {
                        entry.mark_peer_closed();
                    }
                }
                TunnelFrameKind::Open => {}
            }
        }
        let mut map = demux_streams.lock().await;
        for (_, mut entry) in map.drain() {
            entry.mark_peer_closed();
        }
    });

    // 1. Local HTTP/HTTPS proxy listener.
    let http_listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
    let http_proxy_addr = http_listener.local_addr()?;
    spawn_http_forwarder_loop(
        http_listener,
        session_id_str.clone(),
        config.proxy_auth_token.clone(),
        outgoing.clone(),
        Arc::clone(&streams),
        Arc::clone(&next_stream_id),
        cancel.clone(),
    );

    // 2. Optional SOCKS5 TCP listener (RFC 1929 authenticated when proxy_auth_token is set).
    let socks5_proxy_addr = if config.socks5_enabled {
        let socks_listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
        let addr = socks_listener.local_addr()?;
        spawn_socks5_forwarder_loop(
            socks_listener,
            session_id_str.clone(),
            config.proxy_auth_token.clone(),
            outgoing.clone(),
            Arc::clone(&streams),
            Arc::clone(&next_stream_id),
            cancel.clone(),
        );
        Some(addr)
    } else {
        None
    };

    // 3. Optional filtered SSH agent Unix socket listener (0600, relayed raw to Gatehouse).
    let ssh_agent_socket_path = if let Some(sock_path) = config.ssh_agent_socket_path {
        let unix_listener = bind_hardened_unix_socket(&sock_path)?;
        spawn_unix_agent_forwarder_loop(
            unix_listener,
            sock_path.clone(),
            session_id_str.clone(),
            outgoing.clone(),
            Arc::clone(&streams),
            Arc::clone(&next_stream_id),
            cancel.clone(),
        );
        Some(sock_path)
    } else {
        None
    };

    // 4. Optional pinned TCP/SSH tunnel listeners.
    let mut ssh_tunnel_addrs = Vec::with_capacity(ssh_tcp_targets.len());
    for (host, remote_port) in ssh_tcp_targets {
        let tcp_listener = TcpListener::bind(SocketAddr::new(config.bind_address, 0)).await?;
        let local_addr = tcp_listener.local_addr()?;
        ssh_tunnel_addrs.push((host.clone(), remote_port, local_addr));
        spawn_raw_tcp_forwarder_loop(
            tcp_listener,
            host,
            remote_port,
            session_id_str.clone(),
            outgoing.clone(),
            Arc::clone(&streams),
            Arc::clone(&next_stream_id),
            cancel.clone(),
        );
    }

    Ok((
        ForwarderEndpoints {
            http_proxy_addr,
            socks5_proxy_addr,
            ssh_agent_socket_path,
        },
        ssh_tunnel_addrs,
        cancel,
    ))
}

pub(super) async fn open_mux_stream(
    session_id: &str,
    protocol: TunnelProtocol,
    target_host: String,
    target_port: u16,
    outgoing: &mpsc::Sender<TunnelFrame>,
    streams: &StreamMap,
    next_id: &AtomicU64,
) -> Result<(u64, TunnelStreamIo), EgressError> {
    let stream_id = next_id.fetch_add(1, Ordering::Relaxed);
    let (data_tx, data_rx) = mpsc::channel(PER_STREAM_QUEUE_CAPACITY);
    let send_window = Arc::new(AtomicI64::new(i64::from(INITIAL_STREAM_WINDOW)));
    let window_notify = Arc::new(Notify::new());
    let peer_closed = Arc::new(AtomicBool::new(false));
    {
        let mut map = streams.lock().await;
        if map.len() >= MAX_CONCURRENT_STREAMS {
            return Err(EgressError::Upstream(
                "max concurrent tunnel streams reached".into(),
            ));
        }
        map.insert(
            stream_id,
            MuxStreamEntry {
                session_id: session_id.to_owned(),
                data_tx: Some(data_tx),
                send_window: Arc::clone(&send_window),
                window_notify: Arc::clone(&window_notify),
                peer_closed: Arc::clone(&peer_closed),
            },
        );
    }
    if outgoing
        .send(TunnelFrame {
            stream_id,
            session_id: session_id.to_owned(),
            kind: TunnelFrameKind::Open,
            protocol,
            target_host,
            target_port,
            window_delta: INITIAL_STREAM_WINDOW,
            error_message: String::new(),
            payload: Vec::new(),
        })
        .await
        .is_err()
    {
        streams.lock().await.remove(&stream_id);
        return Err(EgressError::TunnelClosed);
    }
    Ok((
        stream_id,
        TunnelStreamIo::new(
            stream_id,
            session_id.to_owned(),
            protocol,
            outgoing.clone(),
            data_rx,
            send_window,
            window_notify,
            peer_closed,
        ),
    ))
}
