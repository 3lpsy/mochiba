use gatehouse_wire::{
    ActorId, RequestId, SessionId, TUNNEL_CREDIT_REFILL_BYTES, TUNNEL_INITIAL_WINDOW_BYTES,
    TunnelEvent, TunnelOperation, TunnelRequest, TunnelTarget,
};
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::mpsc,
    task::JoinSet,
};

type StreamEntry = (ActorId, SessionId, RequestId, mpsc::Sender<TunnelOperation>);

const MAX_ACTIVE_STREAMS: usize = 128;
const STREAM_CHANNEL_CAPACITY: usize = 256;

#[derive(Default)]
pub(super) struct TunnelStreams {
    streams: BTreeMap<RequestId, StreamEntry>,
    tasks: JoinSet<()>,
}

impl TunnelStreams {
    pub async fn dispatch(
        &mut self,
        orchestrator_id: &str,
        connection_id: RequestId,
        manager: Arc<orch_core::SessionManager>,
        request: TunnelRequest,
        output: mpsc::Sender<TunnelEvent>,
    ) {
        self.streams
            .retain(|_, (_, _, _, sender)| !sender.is_closed());
        while self.tasks.try_join_next().is_some() {}
        let id = request.stream_id;
        if let TunnelOperation::Revoke { grant_id } = request.operation {
            let _ = manager
                .tunnel_revoke(request.actor_id, request.session_id, grant_id)
                .await;
            self.streams.retain(|_, (actor, session, grant, _)| {
                *actor != request.actor_id || *session != request.session_id || *grant != grant_id
            });
            return;
        }
        if let TunnelOperation::Open {
            grant_id,
            target,
            expires_at_unix_ms,
        } = &request.operation
        {
            if !self.streams.contains_key(&id) && self.streams.len() < MAX_ACTIVE_STREAMS {
                let (sender, receiver) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
                let grant_id = *grant_id;
                let target = target.clone();
                let expires_at_unix_ms = *expires_at_unix_ms;
                let orch_id = orchestrator_id.to_owned();
                self.streams
                    .insert(id, (request.actor_id, request.session_id, grant_id, sender));
                self.tasks.spawn(async move {
                    let _ = relay(
                        &orch_id,
                        connection_id,
                        manager,
                        &request,
                        grant_id,
                        &target,
                        expires_at_unix_ms,
                        &output,
                        receiver,
                    )
                    .await;
                    let _ = output
                        .send(TunnelEvent {
                            stream_id: id,
                            session_id: request.session_id,
                            operation: TunnelOperation::Close { reason: None },
                        })
                        .await;
                });
                return;
            }
            // Non-blocking send prevents self-deadlocking the control loop draining `output`.
            let _ = output.try_send(TunnelEvent {
                stream_id: id,
                session_id: request.session_id,
                operation: TunnelOperation::Close {
                    reason: Some("tunnel stream capacity reached".into()),
                },
            });
            return;
        }
        if let Some((actor, session, _, sender)) = self.streams.get(&id) {
            let is_close = matches!(request.operation, TunnelOperation::Close { .. });
            if *actor == request.actor_id
                && *session == request.session_id
                && sender.try_send(request.operation).is_ok()
            {
                if is_close {
                    self.streams.remove(&id);
                }
                return;
            }
            self.streams.remove(&id);
        } else if !matches!(request.operation, TunnelOperation::Close { .. }) {
            let _ = output.try_send(TunnelEvent {
                stream_id: id,
                session_id: request.session_id,
                operation: TunnelOperation::Close { reason: None },
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn relay(
    orchestrator_id: &str,
    connection_id: RequestId,
    manager: Arc<orch_core::SessionManager>,
    request: &TunnelRequest,
    grant_id: RequestId,
    target: &TunnelTarget,
    expires_at_unix_ms: u64,
    output: &mpsc::Sender<TunnelEvent>,
    mut input: mpsc::Receiver<TunnelOperation>,
) -> Result<(), ()> {
    let mut socket = manager
        .tunnel_connect(
            orchestrator_id,
            connection_id,
            request,
            grant_id,
            target,
            expires_at_unix_ms,
        )
        .await
        .map_err(|_| ())?;
    let event = |operation| TunnelEvent {
        stream_id: request.stream_id,
        session_id: request.session_id,
        operation,
    };
    send_event(output, event(TunnelOperation::Opened)).await?;
    let mut buffer = vec![0; 32_768];
    let mut send_window = TUNNEL_INITIAL_WINDOW_BYTES;
    let mut unacked_rx = 0_u32;
    loop {
        let max_read = buffer.len().min(send_window as usize);
        tokio::select! {
            bytes = socket.read(&mut buffer[..max_read]), if max_read > 0 => {
                let count = bytes.map_err(|_| ())?;
                if count == 0 {
                    return Ok(());
                }
                send_window = send_window.saturating_sub(u32::try_from(count).unwrap_or(u32::MAX));
                send_event(
                    output,
                    event(TunnelOperation::Data { bytes: buffer[..count].to_vec() }),
                )
                .await?;
            }
            operation = input.recv() => match operation {
                Some(TunnelOperation::Data { bytes }) => {
                    tokio::time::timeout(Duration::from_secs(15), socket.write_all(&bytes))
                        .await
                        .map_err(|_| ())?
                        .map_err(|_| ())?;
                    unacked_rx = unacked_rx
                        .saturating_add(u32::try_from(bytes.len()).unwrap_or(u32::MAX));
                    if unacked_rx >= TUNNEL_CREDIT_REFILL_BYTES {
                        let refill = unacked_rx;
                        unacked_rx = 0;
                        send_event(output, event(TunnelOperation::Credit { bytes: refill })).await?;
                    }
                }
                Some(TunnelOperation::Credit { bytes }) => {
                    send_window = send_window
                        .saturating_add(bytes)
                        .min(TUNNEL_INITIAL_WINDOW_BYTES);
                }
                _ => return Ok(()),
            },
        }
    }
}

async fn send_event(output: &mpsc::Sender<TunnelEvent>, event: TunnelEvent) -> Result<(), ()> {
    tokio::time::timeout(Duration::from_secs(15), output.send(event))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
