use axum::{
    http::{HeaderName, HeaderValue},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use futures_util::Stream;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_accounts::ApiTokens as _;
use mochiba_state::{Gatehouse, Principal, ServerError, streams::AuthRevocationEvent};
use serde::Serialize;
use serde_json::json;
use std::{convert::Infallible, time::Duration};
use tokio::time::{Instant, Interval, MissedTickBehavior};

pub(super) const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);
pub(super) const REAUTH_INTERVAL: Duration = Duration::from_secs(30);

pub(super) fn sse_response<S>(stream: S) -> Response
where
    S: Stream<Item = Result<Event, Infallible>> + Send + 'static,
{
    let mut response = Sse::new(stream)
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
    response
}

pub(super) fn reauth_interval() -> Interval {
    let mut interval = tokio::time::interval_at(Instant::now() + REAUTH_INTERVAL, REAUTH_INTERVAL);
    interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
    interval
}

pub(super) fn json_event(
    name: &'static str,
    id: Option<String>,
    payload: &impl Serialize,
) -> Event {
    let data = serde_json::to_string(payload).unwrap_or_else(|_| "{}".into());
    let event = Event::default().event(name).data(data);
    match id {
        Some(id) => event.id(id),
        None => event,
    }
}

pub(super) fn resync_event(reason: &str) -> Event {
    json_event("resync", None, &json!({ "reason": reason }))
}

pub(super) fn revoked_event() -> Event {
    json_event("revoked", None, &json!({ "reason": "unauthorized" }))
}

pub(super) fn is_revocation_relevant(
    event: &AuthRevocationEvent,
    token_digest: &str,
    actor_id: ActorId,
    session_id: Option<SessionId>,
) -> bool {
    match event {
        AuthRevocationEvent::TokenRevoked {
            token_digest: digest,
        } => digest == token_digest,
        AuthRevocationEvent::ActorRevoked { actor_id: actor } => *actor == actor_id,
        AuthRevocationEvent::SessionRevoked {
            session_id: session,
        } => session_id == Some(*session),
    }
}

pub(super) async fn refresh_principal(
    server: &Gatehouse,
    token_digest: &str,
) -> Result<Principal, ServerError> {
    server.authenticate_digest(token_digest).await
}

pub(super) fn is_auth_or_access_failure(error: ServerError) -> bool {
    matches!(
        error,
        ServerError::Unauthenticated | ServerError::Forbidden | ServerError::NotFound
    )
}
