use super::common::{
    is_auth_or_access_failure, is_revocation_relevant, json_event, reauth_interval,
    refresh_principal, resync_event, revoked_event, sse_response,
};
use crate::catalog::project_session;
use axum::{
    extract::State,
    response::{Response, sse::Event},
};
use futures_util::stream;
use gatehouse_wire::ActorId;
use mochiba_extractors::StreamActor;
use mochiba_state::{
    Gatehouse, Principal, ServerError,
    streams::{AuthRevocationEvent, CatalogSignal, PruneGuard, StreamPermit},
};
use serde_json::json;
use std::convert::Infallible;
use tokio::{
    sync::broadcast::{self, error::RecvError},
    time::Interval,
};
use tokio_util::sync::CancellationToken;

struct CatalogStreamState {
    server: Gatehouse,
    actor: Principal,
    token_digest: String,
    seq: u64,
    closing: bool,
    drain: CancellationToken,
    reauth: Interval,
    revocations: broadcast::Receiver<AuthRevocationEvent>,
    // Receiver drops before PruneGuard so channel pruning sees zero receivers.
    rx: broadcast::Receiver<CatalogSignal>,
    _prune: PruneGuard<ActorId, CatalogSignal>,
    _permit: StreamPermit,
}

pub async fn catalog_stream(
    State(server): State<Gatehouse>,
    stream_actor: StreamActor,
) -> Result<Response, ServerError> {
    let permit = server
        .streams
        .acquire_permit(stream_actor.principal.actor_id)?;
    let revocations = server.streams.subscribe_revocations();
    let (rx, prune) = server
        .streams
        .subscribe_catalog(stream_actor.principal.actor_id);
    let state = CatalogStreamState {
        drain: server.http.drain_token(),
        reauth: reauth_interval(),
        server,
        actor: stream_actor.principal,
        token_digest: stream_actor.token_digest,
        seq: 0,
        closing: false,
        revocations,
        rx,
        _prune: prune,
        _permit: permit,
    };
    Ok(sse_response(stream::unfold(state, next_event)))
}

async fn next_event(
    mut state: CatalogStreamState,
) -> Option<(Result<Event, Infallible>, CatalogStreamState)> {
    loop {
        if state.closing || state.drain.is_cancelled() {
            return None;
        }
        tokio::select! {
            biased;
            () = state.drain.cancelled() => return None,
            rev = state.revocations.recv() => {
                let should_check = match rev {
                    Ok(ev) => is_revocation_relevant(&ev, &state.token_digest, state.actor.actor_id, None),
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => false,
                };
                if should_check && let Some(frame) = reverify_catalog(&mut state).await {
                    return Some((Ok(frame), state));
                }
            }
            _ = state.reauth.tick() => {
                if let Some(frame) = reverify_catalog(&mut state).await {
                    return Some((Ok(frame), state));
                }
            }
            signal = state.rx.recv() => {
                match signal {
                    Ok(CatalogSignal::Upsert { session_id }) => {
                        match project_session(&state.server, &state.actor, session_id).await {
                            Ok(Some(doc)) => {
                                state.seq = state.seq.saturating_add(1);
                                let frame = json_event("catalog_upsert", Some(format!("c:{}", state.seq)), &doc);
                                return Some((Ok(frame), state));
                            }
                            Ok(None) => {}
                            Err(err) if is_auth_or_access_failure(err) => {}
                            Err(_) => return Some((Ok(resync_event("unavailable")), state)),
                        }
                    }
                    Ok(CatalogSignal::Remove { session_id }) => {
                        state.seq = state.seq.saturating_add(1);
                        let frame = json_event(
                            "catalog_remove",
                            Some(format!("c:{}", state.seq)),
                            &json!({ "id": session_id }),
                        );
                        return Some((Ok(frame), state));
                    }
                    Ok(CatalogSignal::Refresh) => {
                        return Some((Ok(resync_event("refresh")), state));
                    }
                    Err(RecvError::Lagged(_)) => {
                        return Some((Ok(resync_event("lagged")), state));
                    }
                    Err(RecvError::Closed) => return None,
                }
            }
        }
    }
}

async fn reverify_catalog(state: &mut CatalogStreamState) -> Option<Event> {
    match refresh_principal(&state.server, &state.token_digest).await {
        Ok(fresh) => {
            state.actor = fresh;
            None
        }
        Err(err) if is_auth_or_access_failure(err) => {
            state.closing = true;
            Some(revoked_event())
        }
        Err(_) => None,
    }
}
