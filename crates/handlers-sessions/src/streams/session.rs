use super::{
    common::{
        REAUTH_INTERVAL, is_auth_or_access_failure, is_revocation_relevant, reauth_interval,
        refresh_principal, revoked_event, sse_response,
    },
    cursor::{last_event_id_header, parse_session_last_event_id},
    session_catchup::{SessionCatchup, handle_signal, step_catchup},
};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{Response, sse::Event},
};
use futures_util::stream;
use gatehouse_wire::SessionId;
use mochiba_extractors::StreamActor;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    streams::{AuthRevocationEvent, PruneGuard, SessionSignal, StreamPermit},
};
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
pub struct SessionStreamQuery {
    pub after_sequence: Option<u64>,
    pub after_message: Option<u64>,
}

pub(super) struct SessionStreamState {
    pub server: Gatehouse,
    pub actor: Principal,
    pub token_digest: String,
    pub session_id: SessionId,
    pub session_key: String,
    pub event_cursor: u64,
    pub msg_cursor: u64,
    pub pending: VecDeque<Event>,
    pub catchup: SessionCatchup,
    pub closing: bool,
    pub drain: CancellationToken,
    pub reauth: Interval,
    pub next_reauth: Instant,
    pub revocations: broadcast::Receiver<AuthRevocationEvent>,
    // Receiver drops before PruneGuard so channel pruning sees zero receivers.
    pub rx: broadcast::Receiver<SessionSignal>,
    pub _prune: PruneGuard<SessionId, SessionSignal>,
    pub _permit: StreamPermit,
}

pub async fn session_stream(
    State(server): State<Gatehouse>,
    stream_actor: StreamActor,
    Path(session_id): Path<SessionId>,
    Query(query): Query<SessionStreamQuery>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    let (hdr_ev, hdr_msg) = match last_event_id_header(&headers)? {
        Some(raw) => parse_session_last_event_id(raw)?,
        None => (None, None),
    };
    let event_cursor = query.after_sequence.unwrap_or(0).max(hdr_ev.unwrap_or(0));
    let msg_cursor = query.after_message.unwrap_or(0).max(hdr_msg.unwrap_or(0));
    let session_key = session_id.to_string();
    server
        .session(&stream_actor.principal, &session_key)
        .await?;
    let permit = server
        .streams
        .acquire_permit(stream_actor.principal.actor_id)?;
    let revocations = server.streams.subscribe_revocations();
    let (rx, prune) = server.streams.subscribe_session(session_id);
    let state = SessionStreamState {
        drain: server.http.drain_token(),
        reauth: reauth_interval(),
        next_reauth: Instant::now() + REAUTH_INTERVAL,
        server,
        actor: stream_actor.principal,
        token_digest: stream_actor.token_digest,
        session_id,
        session_key,
        event_cursor,
        msg_cursor,
        pending: VecDeque::new(),
        catchup: SessionCatchup::start_all(false),
        closing: false,
        revocations,
        rx,
        _prune: prune,
        _permit: permit,
    };
    Ok(sse_response(stream::unfold(state, next_event)))
}

async fn next_event(
    mut state: SessionStreamState,
) -> Option<(Result<Event, Infallible>, SessionStreamState)> {
    loop {
        if state.drain.is_cancelled() {
            return None;
        }
        if !state.closing && poll_pending_revocation_or_reauth(&mut state) {
            reverify_session(&mut state).await;
        }
        if let Some(frame) = state.pending.pop_front() {
            return Some((Ok(frame), state));
        }
        if state.closing {
            return None;
        }
        if state.catchup.is_active() {
            step_catchup(&mut state).await;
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
                    reverify_session(&mut state).await;
                }
            }
            _ = state.reauth.tick() => {
                reverify_session(&mut state).await;
            }
            signal = state.rx.recv() => {
                match signal {
                    Ok(sig) => handle_signal(&mut state, sig),
                    Err(RecvError::Lagged(_)) => {
                        state.catchup.restart_all(true);
                    }
                    Err(RecvError::Closed) => return None,
                }
            }
        }
    }
}

/// Checks queued revocations and re-auth deadline before yielding any buffered frame.
fn poll_pending_revocation_or_reauth(state: &mut SessionStreamState) -> bool {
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

async fn reverify_session(state: &mut SessionStreamState) {
    state.next_reauth = Instant::now() + REAUTH_INTERVAL;
    match refresh_principal(&state.server, &state.token_digest).await {
        Ok(fresh) => {
            state.actor = fresh;
            if let Err(err) = state.server.session(&state.actor, &state.session_key).await
                && is_auth_or_access_failure(err)
            {
                state.pending.clear();
                state.pending.push_back(revoked_event());
                state.catchup.reset_idle();
                state.closing = true;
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
