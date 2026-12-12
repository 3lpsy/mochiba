use super::{
    common::{
        REAUTH_INTERVAL, is_auth_or_access_failure, is_revocation_relevant, json_event,
        reauth_interval, refresh_principal, resync_event, revoked_event, sse_response,
    },
    cursor::last_event_id_header,
};
use axum::{
    extract::{Path, Query, State},
    http::HeaderMap,
    response::{Response, sse::Event},
};
use futures_util::stream;
use gatehouse_wire::{EgressTrafficEvent, SessionId};
use mochiba_extractors::StreamActor;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionRecord,
    streams::{AuthRevocationEvent, PruneGuard, StreamPermit},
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
pub struct EgressStreamQuery {
    #[serde(alias = "after_event_id")]
    pub after: Option<String>,
}

struct SessionEgressStreamState {
    server: Gatehouse,
    actor: Principal,
    token_digest: String,
    session_id: SessionId,
    session_key: String,
    last_seq: u64,
    pending: VecDeque<Event>,
    closing: bool,
    drain: CancellationToken,
    reauth: Interval,
    next_reauth: Instant,
    revocations: broadcast::Receiver<AuthRevocationEvent>,
    // Receiver drops before PruneGuard so channel pruning sees zero receivers.
    rx: broadcast::Receiver<EgressTrafficEvent>,
    _prune: PruneGuard<SessionId, EgressTrafficEvent>,
    _permit: StreamPermit,
}

pub async fn egress_stream(
    State(server): State<Gatehouse>,
    stream_actor: StreamActor,
    Path(session_id): Path<SessionId>,
    Query(query): Query<EgressStreamQuery>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    let session_key = session_id.to_string();
    ensure_egress_session_access(&server, &stream_actor.principal, &session_key).await?;
    let after = query.after.or_else(|| {
        last_event_id_header(&headers)
            .ok()
            .flatten()
            .map(str::to_owned)
    });
    let permit = server
        .streams
        .acquire_permit(stream_actor.principal.actor_id)?;
    let revocations = server.streams.subscribe_revocations();
    // Subscribe before ring catch-up so live events cannot be missed between snapshots.
    let (rx, prune) = server.streams.subscribe_egress_session(session_id);
    let mut pending = VecDeque::new();
    let parsed_cursor = server.egress_traffic.parse_cursor(after.as_deref());
    if after.as_deref().is_some_and(|raw| !raw.trim().is_empty()) && parsed_cursor.is_none() {
        pending.push_back(resync_event("cursor_reset"));
    }
    let mut last_seq = parsed_cursor.unwrap_or(0);
    for event in server
        .egress_traffic
        .session_after(session_id, after.as_deref())
    {
        if let Some(seq) = server.egress_traffic.event_seq(&event.event_id) {
            last_seq = last_seq.max(seq);
        }
        pending.push_back(traffic_event(&event));
    }
    let state = SessionEgressStreamState {
        drain: server.http.drain_token(),
        reauth: reauth_interval(),
        next_reauth: Instant::now() + REAUTH_INTERVAL,
        server,
        actor: stream_actor.principal,
        token_digest: stream_actor.token_digest,
        session_id,
        session_key,
        last_seq,
        pending,
        closing: false,
        revocations,
        rx,
        _prune: prune,
        _permit: permit,
    };
    Ok(sse_response(stream::unfold(state, next_event)))
}

async fn ensure_egress_session_access(
    server: &Gatehouse,
    actor: &Principal,
    session_key: &str,
) -> Result<(), ServerError> {
    if actor.is_admin {
        let _: (_, SessionRecord) = server.document("sessions", session_key).await?;
        return Ok(());
    }
    server.session(actor, session_key).await?;
    Ok(())
}

async fn next_event(
    mut state: SessionEgressStreamState,
) -> Option<(Result<Event, Infallible>, SessionEgressStreamState)> {
    loop {
        if state.drain.is_cancelled() {
            return None;
        }
        if !state.closing && poll_revocation_or_reauth(&mut state) {
            reverify(&mut state).await;
        }
        if let Some(frame) = state.pending.pop_front() {
            return Some((Ok(frame), state));
        }
        if state.closing {
            return None;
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
                    reverify(&mut state).await;
                }
            }
            _ = state.reauth.tick() => {
                reverify(&mut state).await;
            }
            item = state.rx.recv() => {
                match item {
                    Ok(event) => {
                        let seq = state
                            .server
                            .egress_traffic
                            .event_seq(&event.event_id)
                            .unwrap_or(0);
                        if seq == 0 || seq > state.last_seq {
                            state.last_seq = state.last_seq.max(seq);
                            state.pending.push_back(traffic_event(&event));
                        }
                    }
                    Err(RecvError::Lagged(_)) => {
                        let cursor = state.last_seq.to_string();
                        for event in state.server.egress_traffic.session_after(state.session_id, Some(&cursor)) {
                            let seq = state
                                .server
                                .egress_traffic
                                .event_seq(&event.event_id)
                                .unwrap_or(0);
                            if seq > state.last_seq {
                                state.last_seq = seq;
                                state.pending.push_back(traffic_event(&event));
                            }
                        }
                        state.pending.push_back(resync_event("lagged"));
                    }
                    Err(RecvError::Closed) => return None,
                }
            }
        }
    }
}

fn poll_revocation_or_reauth(state: &mut SessionEgressStreamState) -> bool {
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

async fn reverify(state: &mut SessionEgressStreamState) {
    state.next_reauth = Instant::now() + REAUTH_INTERVAL;
    match refresh_principal(&state.server, &state.token_digest).await {
        Ok(fresh) => {
            state.actor = fresh;
            if let Err(err) =
                ensure_egress_session_access(&state.server, &state.actor, &state.session_key).await
                && is_auth_or_access_failure(err)
            {
                state.pending.clear();
                state.pending.push_back(revoked_event());
                state.closing = true;
            }
        }
        Err(err) if is_auth_or_access_failure(err) => {
            state.pending.clear();
            state.pending.push_back(revoked_event());
            state.closing = true;
        }
        Err(_) => {}
    }
}

fn traffic_event(event: &EgressTrafficEvent) -> Event {
    json_event("traffic", Some(event.event_id.clone()), event)
}
