use crate::{PreviewAccess as _, lease::preview_scope};
use gatehouse_wire::{
    RequestId, ServiceProtocol, TUNNEL_CREDIT_REFILL_BYTES, TUNNEL_INITIAL_WINDOW_BYTES,
    TunnelEvent, TunnelOperation, TunnelRequest, TunnelTarget,
};
use mochiba_state::{
    Gatehouse, ServerError,
    preview::{PreviewLease, PreviewStream},
};
use mochiba_terminal::TerminalConnections as _;
use std::{pin::pin, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
};

const MAX_PREVIEW_STREAMS: usize = 256;
const STREAM_CHANNEL_CAPACITY: usize = 256;

pub(crate) async fn handle_tunnel_event(
    server: &Gatehouse,
    machine: &str,
    connection: RequestId,
    event: TunnelEvent,
) -> Result<(), ServerError> {
    let mut hub = server.previews.lock().await;
    let Some(stream) = hub.streams.get(&event.stream_id) else {
        return Ok(());
    };
    if stream.lease.machine != machine
        || stream.lease.connection != connection
        || stream.lease.session != event.session_id
    {
        return Err(ServerError::Forbidden);
    }
    if stream.output.try_send(event.operation).is_err() {
        hub.streams.remove(&event.stream_id);
    }
    Ok(())
}

pub(crate) async fn open_preview_stream(
    server: &Gatehouse,
    lease: Arc<PreviewLease>,
) -> Result<tokio::io::DuplexStream, ServerError> {
    server.ensure_preview_lease(&lease).await?;
    let sender = server
        .editor_sender(&lease.machine, lease.connection)
        .await?;
    let id = RequestId::new();
    let request = |operation| {
        orch_control::ServerMessage::Tunnel(TunnelRequest {
            stream_id: id,
            session_id: lease.session,
            actor_id: lease.actor,
            operation,
        })
    };
    let cleanup_scope = server.http.track()?;
    let (permit, mut receive) = register_stream(server, id, &lease).await?;
    let cleanup_server = server.clone();
    let cleanup = Box::pin(gatehouse_telemetry::in_current_context(async move {
        cleanup_server.previews.lock().await.streams.remove(&id);
    }));
    let mut guard = StreamGuard {
        cleanup_scope: Some(cleanup_scope),
        cleanup: Some(cleanup),
        sender: sender.clone(),
        close: Some(request(TunnelOperation::Close { reason: None })),
    };
    let open = request(TunnelOperation::Open {
        grant_id: lease.preview_id,
        target: TunnelTarget::SessionLoopback {
            port: lease.port,
            protocol: ServiceProtocol::Http,
        },
        expires_at_unix_ms: lease.expires_at_unix_ms,
    });
    if !matches!(
        tokio::time::timeout(Duration::from_secs(5), sender.send(open)).await,
        Ok(Ok(()))
    ) {
        guard.close = None;
        server.previews.lock().await.streams.remove(&id);
        return Err(ServerError::Unavailable);
    }
    let ready = tokio::time::timeout(Duration::from_secs(10), receive.recv()).await;
    if !matches!(ready, Ok(Some(TunnelOperation::Opened))) {
        server.previews.lock().await.streams.remove(&id);
        return Err(ServerError::Unavailable);
    }
    let (browser, relay_left) = tokio::io::duplex(131_072);
    let (relay_right, tunnel_pump) = tokio::io::duplex(131_072);
    let task_server = server.clone();
    server.http.spawn(async move {
        let mut guard = guard;
        let mut relay_fut = pin!(permit.relay(relay_left, relay_right));
        let mut bridge_fut = pin!(bridge_tunnel_io(
            tunnel_pump,
            &sender,
            &mut receive,
            id,
            &lease,
        ));
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.tick().await;
        let mut is_bridge_done = false;
        loop {
            tokio::select! {
                _ = &mut relay_fut => break,
                () = &mut bridge_fut, if !is_bridge_done => {
                    is_bridge_done = true;
                }
                _ = tick.tick() => {
                    if task_server.ensure_preview_lease(&lease).await.is_err() {
                        break;
                    }
                }
            }
        }
        task_server.previews.lock().await.streams.remove(&id);
        if let Some(close) = guard.close.take() {
            let _ = tokio::time::timeout(Duration::from_secs(5), sender.send(close)).await;
        }
    })?;
    Ok(browser)
}

async fn register_stream(
    server: &Gatehouse,
    id: RequestId,
    lease: &Arc<PreviewLease>,
) -> Result<(mochiba_tunnel::RelayPermit, mpsc::Receiver<TunnelOperation>), ServerError> {
    let (output, receive) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let mut hub = server.previews.lock().await;
    if hub.streams.len() >= MAX_PREVIEW_STREAMS {
        return Err(ServerError::Unavailable);
    }
    let scope = preview_scope(lease);
    let permit = hub
        .authority
        .acquire(lease.preview_id, &scope)
        .map_err(|error| match error {
            mochiba_tunnel::RelayError::Capacity => ServerError::Unavailable,
            mochiba_tunnel::RelayError::Expired | mochiba_tunnel::RelayError::Revoked => {
                ServerError::Unauthenticated
            }
            _ => ServerError::Forbidden,
        })?;
    hub.streams.insert(
        id,
        PreviewStream {
            lease: Arc::clone(lease),
            output,
        },
    );
    Ok((permit, receive))
}

async fn bridge_tunnel_io(
    mut tunnel: tokio::io::DuplexStream,
    sender: &mpsc::Sender<orch_control::ServerMessage>,
    receive: &mut mpsc::Receiver<TunnelOperation>,
    stream_id: RequestId,
    lease: &PreviewLease,
) {
    let mut buffer = vec![0_u8; 32_768];
    let mut send_window = TUNNEL_INITIAL_WINDOW_BYTES;
    let mut unacked_rx = 0_u32;
    let make_msg = |operation| {
        orch_control::ServerMessage::Tunnel(TunnelRequest {
            stream_id,
            session_id: lease.session,
            actor_id: lease.actor,
            operation,
        })
    };
    loop {
        let max_read = buffer.len().min(send_window as usize);
        tokio::select! {
            result = tunnel.read(&mut buffer[..max_read]), if max_read > 0 => {
                let Ok(count) = result else { break; };
                if count == 0 { break; }
                send_window = send_window.saturating_sub(u32::try_from(count).unwrap_or(u32::MAX));
                let msg = make_msg(TunnelOperation::Data { bytes: buffer[..count].to_vec() });
                if !send_control(sender, msg).await { break; }
            }
            event = receive.recv() => match event {
                Some(TunnelOperation::Data { bytes }) => {
                    if !matches!(tokio::time::timeout(Duration::from_secs(15), tunnel.write_all(&bytes)).await, Ok(Ok(()))) {
                        break;
                    }
                    unacked_rx = unacked_rx.saturating_add(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
                    if unacked_rx >= TUNNEL_CREDIT_REFILL_BYTES {
                        let refill = std::mem::take(&mut unacked_rx);
                        if !send_control(sender, make_msg(TunnelOperation::Credit { bytes: refill })).await {
                            break;
                        }
                    }
                }
                Some(TunnelOperation::Credit { bytes }) => {
                    send_window = send_window.saturating_add(bytes).min(TUNNEL_INITIAL_WINDOW_BYTES);
                }
                _ => {
                    let _ = tunnel.shutdown().await;
                    break;
                }
            },
        }
    }
    // Dropping `tunnel` here delivers EOF to `permit.relay` so buffered bytes flush cleanly.
}

async fn send_control(
    sender: &mpsc::Sender<orch_control::ServerMessage>,
    message: orch_control::ServerMessage,
) -> bool {
    matches!(
        tokio::time::timeout(Duration::from_secs(15), sender.send(message)).await,
        Ok(Ok(()))
    )
}

struct StreamGuard {
    cleanup_scope: Option<tokio_util::task::task_tracker::TaskTrackerToken>,
    cleanup: Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>>,
    sender: mpsc::Sender<orch_control::ServerMessage>,
    close: Option<orch_control::ServerMessage>,
}

impl Drop for StreamGuard {
    fn drop(&mut self) {
        if let Some(close) = self.close.take() {
            let _ = self.sender.try_send(close);
        }
        if let (Some(scope), Some(cleanup)) = (self.cleanup_scope.take(), self.cleanup.take()) {
            mochiba_http_lifecycle::HttpLifecycle::complete(scope, cleanup);
        }
    }
}
