use super::egress_tunnel_runner::{
    SharedStreamSessions, ensure_session_runner, is_machine_still_authorized, remove_stream,
    reset_close_frame, try_send_stream_error,
};
use super::identity::{current, peer};
use super::transport::status;
use futures_util::Stream;
use gatehouse_wire::SessionId;
use mochiba_egress_engine::{TunnelFrame, TunnelFrameKind};
use mochiba_state::{Gatehouse, now};
use orch_control::EgressTunnelFrame;
use std::{
    collections::HashMap,
    pin::Pin,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio_stream::wrappers::ReceiverStream;
use tonic::codegen::BoxFuture;
use tonic::{Request, Response, Status, Streaming};

const OUTGOING_CHANNEL_CAPACITY: usize = 256;
const MAX_CONCURRENT_TUNNELS: usize = 256;
const MAX_STREAMS_PER_TUNNEL: usize = 512;
const REVOCATION_CHECK_INTERVAL: Duration = Duration::from_secs(5);

fn tunnel_semaphore() -> Arc<Semaphore> {
    static SEM: OnceLock<Arc<Semaphore>> = OnceLock::new();
    Arc::clone(SEM.get_or_init(|| Arc::new(Semaphore::new(MAX_CONCURRENT_TUNNELS))))
}

pub(super) struct EgressTunnel(pub Gatehouse);

impl tonic::server::StreamingService<EgressTunnelFrame> for EgressTunnel {
    type Response = EgressTunnelFrame;
    type ResponseStream = Pin<Box<dyn Stream<Item = Result<EgressTunnelFrame, Status>> + Send>>;
    type Future = BoxFuture<Response<Self::ResponseStream>, Status>;

    fn call(&mut self, request: Request<Streaming<EgressTunnelFrame>>) -> Self::Future {
        let server = self.0.clone();
        Box::pin(async move {
            let permit = tunnel_semaphore()
                .try_acquire_owned()
                .map_err(|_| Status::resource_exhausted("max concurrent egress tunnels reached"))?;
            let identity = peer(&server, &request)?;
            let (_, _machine) = current(&server, &identity).await.map_err(status)?;
            let machine_id = identity.binding.orchestrator_id.to_string();
            let cert_expiry = identity.expires_at_unix_seconds;
            let input = request.into_inner();
            let (grpc_tx, grpc_rx) = mpsc::channel(OUTGOING_CHANNEL_CAPACITY);
            tokio::spawn(async move {
                run_tunnel_connection(server, machine_id, cert_expiry, input, grpc_tx, permit)
                    .await;
            });
            Ok(Response::new(
                Box::pin(ReceiverStream::new(grpc_rx)) as Self::ResponseStream
            ))
        })
    }
}

#[allow(clippy::too_many_lines)]
async fn run_tunnel_connection(
    server: Gatehouse,
    machine_id: String,
    cert_expiry: u64,
    mut input: Streaming<EgressTunnelFrame>,
    grpc_tx: mpsc::Sender<Result<EgressTunnelFrame, Status>>,
    _permit: OwnedSemaphorePermit,
) {
    let stream_sessions: SharedStreamSessions = Arc::new(Mutex::new(HashMap::new()));
    let (frame_out_tx, mut frame_out_rx) = mpsc::channel::<TunnelFrame>(OUTGOING_CHANNEL_CAPACITY);
    let forward_tx = grpc_tx.clone();
    let forward_streams = Arc::clone(&stream_sessions);
    let forwarder = tokio::spawn(async move {
        while let Some(frame) = frame_out_rx.recv().await {
            if matches!(frame.kind, TunnelFrameKind::Close | TunnelFrameKind::Error) {
                forward_streams
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&frame.stream_id);
            }
            if forward_tx
                .send(Ok(EgressTunnelFrame::from(frame)))
                .await
                .is_err()
            {
                break;
            }
        }
    });

    let mut session_senders: HashMap<SessionId, mpsc::Sender<TunnelFrame>> = HashMap::new();
    let mut rev_tick = tokio::time::interval(REVOCATION_CHECK_INTERVAL);
    rev_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        let raw = tokio::select! {
            _ = rev_tick.tick() => {
                if !is_machine_still_authorized(&server, &machine_id, cert_expiry).await {
                    let _ = grpc_tx.try_send(Err(Status::permission_denied("machine revoked or expired")));
                    break;
                }
                continue;
            }
            msg = input.message() => match msg {
                Ok(Some(f)) => f,
                _ => break,
            },
        };
        if cert_expiry <= now() {
            let _ = grpc_tx.try_send(Err(Status::unauthenticated("machine certificate expired")));
            break;
        }
        let Ok(frame) = TunnelFrame::try_from(raw) else {
            let _ = grpc_tx.try_send(Err(Status::invalid_argument("invalid egress tunnel frame")));
            break;
        };
        let stream_id = frame.stream_id;
        let Ok(parsed_session) = frame.session_id.parse::<SessionId>() else {
            try_send_stream_error(
                &frame_out_tx,
                stream_id,
                &frame.session_id,
                "invalid session_id",
            );
            continue;
        };

        match frame.kind {
            TunnelFrameKind::Open => {
                let inserted = {
                    let mut map = stream_sessions
                        .lock()
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                    if stream_id == 0
                        || map.contains_key(&stream_id)
                        || map.len() >= MAX_STREAMS_PER_TUNNEL
                    {
                        false
                    } else {
                        map.insert(stream_id, parsed_session);
                        true
                    }
                };
                if !inserted {
                    try_send_stream_error(
                        &frame_out_tx,
                        stream_id,
                        &frame.session_id,
                        "duplicate, zero, or excess stream_id",
                    );
                    continue;
                }
                let Some(entry) = server
                    .egress_sessions
                    .get_for_machine(parsed_session, &machine_id)
                else {
                    remove_stream(&stream_sessions, stream_id);
                    try_send_stream_error(
                        &frame_out_tx,
                        stream_id,
                        &frame.session_id,
                        "session not authorized for machine egress tunnel",
                    );
                    continue;
                };
                let tx = ensure_session_runner(
                    &server,
                    &entry,
                    &mut session_senders,
                    frame_out_tx.clone(),
                    Arc::clone(&stream_sessions),
                );
                if tx.try_send(frame).is_err() {
                    remove_stream(&stream_sessions, stream_id);
                    try_send_stream_error(
                        &frame_out_tx,
                        stream_id,
                        &parsed_session.to_string(),
                        "session egress runner busy or closed",
                    );
                }
            }
            TunnelFrameKind::Data
            | TunnelFrameKind::Fin
            | TunnelFrameKind::Close
            | TunnelFrameKind::Error
            | TunnelFrameKind::WindowUpdate => {
                let bound_session = stream_sessions
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .get(&stream_id)
                    .copied();
                let Some(bound_session) = bound_session else {
                    try_send_stream_error(
                        &frame_out_tx,
                        stream_id,
                        &frame.session_id,
                        "unknown stream_id",
                    );
                    continue;
                };
                if bound_session != parsed_session {
                    remove_stream(&stream_sessions, stream_id);
                    if let Some(tx) = session_senders.get(&bound_session) {
                        let _ = tx.try_send(reset_close_frame(
                            stream_id,
                            bound_session,
                            frame.protocol,
                        ));
                    }
                    try_send_stream_error(
                        &frame_out_tx,
                        stream_id,
                        &bound_session.to_string(),
                        "session_id mismatch on bound stream",
                    );
                    continue;
                }
                if matches!(frame.kind, TunnelFrameKind::Close | TunnelFrameKind::Error) {
                    remove_stream(&stream_sessions, stream_id);
                }
                if let Some(tx) = session_senders.get(&bound_session)
                    && tx.try_send(frame).is_err()
                {
                    remove_stream(&stream_sessions, stream_id);
                    try_send_stream_error(
                        &frame_out_tx,
                        stream_id,
                        &bound_session.to_string(),
                        "session ingress queue full",
                    );
                }
            }
        }
    }

    drop(session_senders);
    drop(frame_out_tx);
    let _ = forwarder.await;
}
