use super::{
    common::{
        REAUTH_INTERVAL, is_auth_or_access_failure, is_revocation_relevant, reauth_interval,
        refresh_principal, revoked_event, sse_response,
    },
    cursor::{last_event_id_header, parse_terminal_last_event_id},
    terminal_catchup::{TerminalCatchup, handle_signal, step_terminal_catchup},
};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{Response, sse::Event},
};
use futures_util::stream;
use gatehouse_wire::{RequestId, SessionId};
use mochiba_extractors::StreamActor;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    streams::{AuthRevocationEvent, PruneGuard, StreamPermit, TerminalSignal},
};
use mochiba_terminal::TerminalService as _;
use serde::Deserialize;
use std::{collections::VecDeque, convert::Infallible};
use tokio::{
    sync::broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
    time::{Instant, Interval},
};
use tokio_util::sync::CancellationToken;

#[derive(Deserialize)]
pub struct TerminalStreamQuery {
    pub after: Option<u64>,
    pub after_sequence: Option<u64>,
}

pub(super) struct TerminalStreamState {
    pub server: Gatehouse,
    pub actor: Principal,
    pub token_digest: String,
    pub session_id: SessionId,
    pub session_key: String,
    pub terminal_id: RequestId,
    pub cursor: u64,
    pub pending: VecDeque<Event>,
    pub catchup: TerminalCatchup,
    pub closing: bool,
    pub drain: CancellationToken,
    pub reauth: Interval,
    pub next_reauth: Instant,
    pub revocations: broadcast::Receiver<AuthRevocationEvent>,
    // Receiver drops before PruneGuard so channel pruning sees zero receivers.
    pub rx: broadcast::Receiver<TerminalSignal>,
    pub _prune: PruneGuard<RequestId, TerminalSignal>,
    pub _permit: StreamPermit,
}

pub async fn terminal_stream(
    State(server): State<Gatehouse>,
    stream_actor: StreamActor,
    Path((session_key, terminal_id)): Path<(String, RequestId)>,
    Query(query): Query<TerminalStreamQuery>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    let session_id: SessionId = session_key.parse().map_err(|_| ServerError::Invalid)?;
    let hdr_cursor = match last_event_id_header(&headers)? {
        Some(raw) => Some(parse_terminal_last_event_id(raw)?),
        None => None,
    };
    let cursor = query
        .after
        .unwrap_or(0)
        .max(query.after_sequence.unwrap_or(0))
        .max(hdr_cursor.unwrap_or(0));
    // Verify terminal read authorization, machine liveness, and cursor bounds before 200.
    let initial = server
        .touch_terminal(&stream_actor.principal, &session_key, terminal_id)
        .await?;
    if cursor > initial.latest {
        return Err(ServerError::Invalid);
    }
    let permit = server
        .streams
        .acquire_permit(stream_actor.principal.actor_id)?;
    let revocations = server.streams.subscribe_revocations();
    let (rx, prune) = server.streams.subscribe_terminal(terminal_id);
    let state = TerminalStreamState {
        drain: server.http.drain_token(),
        reauth: reauth_interval(),
        next_reauth: Instant::now() + REAUTH_INTERVAL,
        server,
        actor: stream_actor.principal,
        token_digest: stream_actor.token_digest,
        session_id,
        session_key,
        terminal_id,
        cursor,
        pending: VecDeque::new(),
        catchup: TerminalCatchup::start(true, false),
        closing: false,
        revocations,
        rx,
        _prune: prune,
        _permit: permit,
    };
    Ok(sse_response(stream::unfold(state, next_event)))
}

async fn next_event(
    mut state: TerminalStreamState,
) -> Option<(Result<Event, Infallible>, TerminalStreamState)> {
    loop {
        if state.drain.is_cancelled() {
            return None;
        }
        if !state.closing && poll_pending_revocation_or_reauth(&mut state) {
            reverify_terminal(&mut state).await;
        }
        if let Some(frame) = state.pending.pop_front() {
            return Some((Ok(frame), state));
        }
        if state.closing {
            return None;
        }
        if state.catchup.active {
            step_terminal_catchup(&mut state).await;
            continue;
        }
        tokio::select! {
            biased;
            () = state.drain.cancelled() => return None,
            rev = state.revocations.recv() => {
                let should_check = match rev {
                    Ok(ev) => is_revocation_relevant(&ev, &state.token_digest, state.actor.actor_id, Some(state.session_id)),
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => false,
                };
                if should_check {
                    reverify_terminal(&mut state).await;
                }
            }
            _ = state.reauth.tick() => {
                reverify_terminal(&mut state).await;
            }
            signal = state.rx.recv() => {
                match signal {
                    Ok(sig) => handle_signal(&mut state, sig),
                    Err(RecvError::Lagged(_)) => {
                        state.catchup.trigger(true, true);
                    }
                    Err(RecvError::Closed) => return None,
                }
            }
        }
    }
}

/// Checks queued revocations and re-auth deadline before yielding any buffered frame.
fn poll_pending_revocation_or_reauth(state: &mut TerminalStreamState) -> bool {
    let mut should_check = Instant::now() >= state.next_reauth;
    loop {
        match state.revocations.try_recv() {
            Ok(ev) => {
                if is_revocation_relevant(
                    &ev,
                    &state.token_digest,
                    state.actor.actor_id,
                    Some(state.session_id),
                ) {
                    should_check = true;
                }
            }
            Err(TryRecvError::Lagged(_)) => should_check = true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    should_check
}

async fn reverify_terminal(state: &mut TerminalStreamState) {
    state.next_reauth = Instant::now() + REAUTH_INTERVAL;
    match refresh_principal(&state.server, &state.token_digest).await {
        Ok(fresh) => {
            state.actor = fresh;
            match state
                .server
                .touch_terminal(&state.actor, &state.session_key, state.terminal_id)
                .await
            {
                Ok(liveness) => {
                    if liveness.is_closed {
                        state.catchup.trigger(true, false);
                    }
                }
                Err(err) if is_auth_or_access_failure(err) => {
                    state.pending.clear();
                    state.pending.push_back(revoked_event());
                    state.catchup.reset_idle();
                    state.closing = true;
                }
                Err(_) => {}
            }
        }
        Err(err) if is_auth_or_access_failure(err) => {
            state.pending.clear();
            state.pending.push_back(revoked_event());
            state.catchup.reset_idle();
            state.closing = true;
        }
        Err(_) => {}
    }
}
