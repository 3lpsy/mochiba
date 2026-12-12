use super::{
    AuthRevocationEvent, CatalogSignal, MAX_STREAMS_GLOBAL, MAX_STREAMS_PER_ACTOR, SessionSignal,
    StreamHub, TerminalSignal,
};
use crate::ServerError;
use gatehouse_wire::{ActorId, RequestId, SessionId};
use terminal_history::TerminalChunk;
use tokio::sync::broadcast::error::TryRecvError;

#[test]
fn per_actor_permit_cap_enforced_and_released_on_drop() {
    let hub = StreamHub::new();
    let actor = ActorId::new();
    let mut permits = Vec::new();
    for _ in 0..MAX_STREAMS_PER_ACTOR {
        permits.push(hub.acquire_permit(actor).unwrap());
    }
    assert_eq!(hub.active_streams_for_actor(actor), MAX_STREAMS_PER_ACTOR);
    assert_eq!(hub.active_streams_global(), MAX_STREAMS_PER_ACTOR);
    assert!(matches!(
        hub.acquire_permit(actor),
        Err(ServerError::TooManyRequests)
    ));

    permits.pop();
    assert_eq!(
        hub.active_streams_for_actor(actor),
        MAX_STREAMS_PER_ACTOR - 1
    );
    let replacement = hub.acquire_permit(actor).unwrap();
    permits.push(replacement);
    assert_eq!(hub.active_streams_for_actor(actor), MAX_STREAMS_PER_ACTOR);

    drop(permits);
    assert_eq!(hub.active_streams_for_actor(actor), 0);
    assert_eq!(hub.active_streams_global(), 0);
}

#[test]
fn global_permit_cap_enforced_and_cleaned_up() {
    let hub = StreamHub::new();
    let mut permits = Vec::with_capacity(MAX_STREAMS_GLOBAL);
    for _ in 0..MAX_STREAMS_GLOBAL {
        permits.push(hub.acquire_permit(ActorId::new()).unwrap());
    }
    assert_eq!(hub.active_streams_global(), MAX_STREAMS_GLOBAL);
    assert!(matches!(
        hub.acquire_permit(ActorId::new()),
        Err(ServerError::TooManyRequests)
    ));

    permits.clear();
    assert_eq!(hub.active_streams_global(), 0);
    assert!(hub.acquire_permit(ActorId::new()).is_ok());
}

#[test]
fn channels_prune_when_last_receiver_drops_and_handle_lag() {
    let hub = StreamHub::new();
    let session_id = SessionId::new();
    let actor_id = ActorId::new();
    let terminal_id = RequestId::new();

    let (mut s_rx, s_guard) = hub.subscribe_session(session_id);
    let (mut c_rx, c_guard) = hub.subscribe_catalog(actor_id);
    let (mut t_rx, t_guard) = hub.subscribe_terminal(terminal_id);
    assert_eq!(hub.active_session_channels(), 1);
    assert_eq!(hub.active_catalog_channels(), 1);
    assert_eq!(hub.active_terminal_channels(), 1);

    for seq in 1..=300 {
        hub.publish_session(
            session_id,
            SessionSignal::Status {
                status: "running".into(),
                failure_reason: None,
                last_sequence: seq,
                end_status: None,
            },
        );
    }
    assert!(matches!(s_rx.try_recv(), Err(TryRecvError::Lagged(_))));

    hub.publish_catalog(actor_id, CatalogSignal::Upsert { session_id });
    assert_eq!(
        c_rx.try_recv().unwrap(),
        CatalogSignal::Upsert { session_id }
    );

    hub.publish_terminal(
        terminal_id,
        TerminalSignal::Output(TerminalChunk {
            sequence: 1,
            bytes: b"hi".to_vec(),
        }),
    );
    assert!(matches!(t_rx.try_recv(), Ok(TerminalSignal::Output(_))));

    // Receiver drops before guard so PruneGuard sees zero receivers and removes the key.
    drop(s_rx);
    drop(s_guard);
    drop(c_rx);
    drop(c_guard);
    drop(t_rx);
    drop(t_guard);
    assert_eq!(hub.active_session_channels(), 0);
    assert_eq!(hub.active_catalog_channels(), 0);
    assert_eq!(hub.active_terminal_channels(), 0);
}

#[test]
fn publish_prunes_orphaned_channel_if_guard_dropped_before_receiver() {
    let hub = StreamHub::new();
    let session_id = SessionId::new();
    let (rx, guard) = hub.subscribe_session(session_id);
    drop(guard);
    // Still active while rx lives.
    assert_eq!(hub.active_session_channels(), 1);
    drop(rx);
    hub.publish_session(
        session_id,
        SessionSignal::Status {
            status: "stopped".into(),
            failure_reason: None,
            last_sequence: 0,
            end_status: None,
        },
    );
    assert_eq!(hub.active_session_channels(), 0);
}

#[test]
fn revocation_broadcast_delivers_all_variants() {
    let hub = StreamHub::new();
    let mut rx = hub.subscribe_revocations();
    let actor_id = ActorId::new();
    let session_id = SessionId::new();

    hub.publish_revocation(AuthRevocationEvent::TokenRevoked {
        token_digest: "abc".into(),
    });
    hub.publish_revocation(AuthRevocationEvent::ActorRevoked { actor_id });
    hub.publish_revocation(AuthRevocationEvent::SessionRevoked { session_id });

    assert_eq!(
        rx.try_recv().unwrap(),
        AuthRevocationEvent::TokenRevoked {
            token_digest: "abc".into()
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        AuthRevocationEvent::ActorRevoked { actor_id }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        AuthRevocationEvent::SessionRevoked { session_id }
    );
}
