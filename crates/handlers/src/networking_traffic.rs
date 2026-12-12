use axum::{
    extract::{Query, State},
    http::{HeaderMap, HeaderName, HeaderValue},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::stream;
use gatehouse_wire::{EgressTrafficDecision, EgressTrafficEvent, SessionId};
use mochiba_accounts::ApiTokens as _;
use mochiba_extractors::StreamActor;
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionRecord,
    streams::{AuthRevocationEvent, StreamPermit},
};
use serde::Deserialize;
use serde_json::json;
use std::{collections::VecDeque, convert::Infallible, time::Duration};
use tokio::{
    sync::broadcast::{
        self,
        error::{RecvError, TryRecvError},
    },
    time::{Instant, Interval, MissedTickBehavior},
};
use tokio_util::sync::CancellationToken;

const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
const REAUTH_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Deserialize)]
pub struct GlobalTrafficQuery {
    #[serde(alias = "after_event_id")]
    pub after: Option<String>,
    pub session_id: Option<SessionId>,
    pub machine_id: Option<String>,
    pub host: Option<String>,
    pub decision: Option<EgressTrafficDecision>,
}

struct TrafficFilter {
    session_id: Option<SessionId>,
    machine_id: Option<String>,
    host: Option<String>,
    decision: Option<EgressTrafficDecision>,
}

struct GlobalTrafficStreamState {
    server: Gatehouse,
    actor: Principal,
    token_digest: String,
    filter: TrafficFilter,
    last_seq: u64,
    pending: VecDeque<Event>,
    closing: bool,
    drain: CancellationToken,
    reauth: Interval,
    next_reauth: Instant,
    revocations: broadcast::Receiver<AuthRevocationEvent>,
    rx: broadcast::Receiver<EgressTrafficEvent>,
    _permit: StreamPermit,
}

/// Admin-only SSE stream of global egress traffic with server-side filters and catch-up.
pub async fn traffic_stream(
    State(server): State<Gatehouse>,
    stream_actor: StreamActor,
    Query(query): Query<GlobalTrafficQuery>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    stream_actor.principal.ensure_admin()?;
    if let Some(machine_id) = &query.machine_id {
        mochiba_state::ensure_name(machine_id)?;
    }
    let after = query.after.or_else(|| {
        headers
            .get("last-event-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned)
    });
    let filter = TrafficFilter {
        session_id: query.session_id,
        machine_id: query.machine_id,
        host: query
            .host
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| !h.is_empty()),
        decision: query.decision,
    };
    let permit = server
        .streams
        .acquire_permit(stream_actor.principal.actor_id)?;
    let revocations = server.streams.subscribe_revocations();
    let rx = server.streams.subscribe_egress_global();

    let mut pending = VecDeque::new();
    let parsed_cursor = server.egress_traffic.parse_cursor(after.as_deref());
    if after.as_deref().is_some_and(|raw| !raw.trim().is_empty()) && parsed_cursor.is_none() {
        pending.push_back(
            Event::default()
                .event("resync")
                .data(json!({"reason": "cursor_reset"}).to_string()),
        );
    }
    let mut last_seq = parsed_cursor.unwrap_or(0);
    for event in server.egress_traffic.global_after(after.as_deref()) {
        if is_matching_filter(&server, &event, &filter).await {
            if let Some(seq) = server.egress_traffic.event_seq(&event.event_id) {
                last_seq = last_seq.max(seq);
            }
            pending.push_back(traffic_event(&event));
        }
    }

    let mut reauth = tokio::time::interval_at(Instant::now() + REAUTH_INTERVAL, REAUTH_INTERVAL);
    reauth.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let state = GlobalTrafficStreamState {
        drain: server.http.drain_token(),
        reauth,
        next_reauth: Instant::now() + REAUTH_INTERVAL,
        server,
        actor: stream_actor.principal,
        token_digest: stream_actor.token_digest,
        filter,
        last_seq,
        pending,
        closing: false,
        revocations,
        rx,
        _permit: permit,
    };

    let mut response = Sse::new(stream::unfold(state, next_event))
        .keep_alive(
            KeepAlive::new()
                .interval(KEEPALIVE_INTERVAL)
                .text("keepalive"),
        )
        .into_response();
    response.headers_mut().insert(
        HeaderName::from_static("x-accel-buffering"),
        HeaderValue::from_static("no"),
    );
    response.headers_mut().insert(
        axum::http::header::CACHE_CONTROL,
        HeaderValue::from_static("no-store"),
    );
    Ok(response)
}

async fn next_event(
    mut state: GlobalTrafficStreamState,
) -> Option<(Result<Event, Infallible>, GlobalTrafficStreamState)> {
    loop {
        if state.drain.is_cancelled() {
            return None;
        }
        if !state.closing && poll_revocation_or_reauth(&mut state) {
            reverify_admin(&mut state).await;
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
                    Ok(AuthRevocationEvent::TokenRevoked { token_digest }) => token_digest == state.token_digest,
                    Ok(AuthRevocationEvent::ActorRevoked { actor_id }) => actor_id == state.actor.actor_id,
                    Ok(AuthRevocationEvent::SessionRevoked { .. }) | Err(RecvError::Closed) => false,
                    Err(RecvError::Lagged(_)) => true,
                };
                if should_check {
                    reverify_admin(&mut state).await;
                }
            }
            _ = state.reauth.tick() => {
                reverify_admin(&mut state).await;
            }
            item = state.rx.recv() => match item {
                Ok(event) => {
                    let seq = state.server.egress_traffic.event_seq(&event.event_id).unwrap_or(0);
                    if (seq == 0 || seq > state.last_seq)
                        && is_matching_filter(&state.server, &event, &state.filter).await
                    {
                        state.last_seq = state.last_seq.max(seq);
                        state.pending.push_back(traffic_event(&event));
                    }
                }
                Err(RecvError::Lagged(_)) => {
                    let cursor = state.last_seq.to_string();
                    for event in state.server.egress_traffic.global_after(Some(&cursor)) {
                        let seq = state.server.egress_traffic.event_seq(&event.event_id).unwrap_or(0);
                        if seq > state.last_seq
                            && is_matching_filter(&state.server, &event, &state.filter).await
                        {
                            state.last_seq = seq;
                            state.pending.push_back(traffic_event(&event));
                        }
                    }
                    state.pending.push_back(
                        Event::default()
                            .event("resync")
                            .data(json!({"reason": "lagged"}).to_string()),
                    );
                }
                Err(RecvError::Closed) => return None,
            },
        }
    }
}

async fn is_matching_filter(
    server: &Gatehouse,
    event: &EgressTrafficEvent,
    filter: &TrafficFilter,
) -> bool {
    if filter.session_id.is_some_and(|sid| event.session_id != sid) {
        return false;
    }
    if filter.decision.is_some_and(|dec| event.decision != dec) {
        return false;
    }
    if let Some(host_sub) = &filter.host
        && !event.host.to_ascii_lowercase().contains(host_sub)
    {
        return false;
    }
    if let Some(expected_machine) = filter.machine_id.as_deref() {
        let machine_id =
            if let Some(cached) = server.egress_traffic.session_machine(event.session_id) {
                cached
            } else {
                let Ok((_, session)) = server
                    .document::<SessionRecord>("sessions", &event.session_id.to_string())
                    .await
                else {
                    return false;
                };
                server
                    .egress_traffic
                    .register_session_machine(event.session_id, session.machine_id.clone());
                session.machine_id
            };
        if machine_id != expected_machine {
            return false;
        }
    }
    true
}

fn poll_revocation_or_reauth(state: &mut GlobalTrafficStreamState) -> bool {
    let mut should_check = Instant::now() >= state.next_reauth;
    loop {
        match state.revocations.try_recv() {
            Ok(AuthRevocationEvent::TokenRevoked { token_digest })
                if token_digest == state.token_digest =>
            {
                should_check = true;
            }
            Ok(AuthRevocationEvent::ActorRevoked { actor_id })
                if actor_id == state.actor.actor_id =>
            {
                should_check = true;
            }
            Ok(_) => {}
            Err(TryRecvError::Lagged(_)) => should_check = true,
            Err(TryRecvError::Empty | TryRecvError::Closed) => break,
        }
    }
    should_check
}

async fn reverify_admin(state: &mut GlobalTrafficStreamState) {
    state.next_reauth = Instant::now() + REAUTH_INTERVAL;
    match state.server.authenticate_digest(&state.token_digest).await {
        Ok(fresh) if fresh.is_admin => state.actor = fresh,
        Ok(_)
        | Err(ServerError::Unauthenticated | ServerError::Forbidden | ServerError::NotFound) => {
            state.pending.clear();
            state.pending.push_back(
                Event::default()
                    .event("revoked")
                    .data(json!({"reason": "unauthorized"}).to_string()),
            );
            state.closing = true;
        }
        Err(_) => {}
    }
}

fn traffic_event(event: &EgressTrafficEvent) -> Event {
    let data = serde_json::to_string(event).unwrap_or_else(|_| "{}".into());
    Event::default()
        .event("traffic")
        .id(event.event_id.clone())
        .data(data)
}
