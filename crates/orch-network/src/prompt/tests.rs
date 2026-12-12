use super::{NetworkPromptBroker, PromptBrokerConfig, PromptGrant, SessionGrantKey};
use crate::NetworkError;
use gatehouse_wire::{
    ApprovalDecision, HarnessEvent, NetworkPromptOutcome, RequestId, ServiceProtocol, TurnId,
};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::mpsc;

fn key(host: &str) -> SessionGrantKey {
    SessionGrantKey {
        host: host.into(),
        port: 443,
        protocol: ServiceProtocol::Https,
    }
}

fn setup(
    timeout: Duration,
) -> (
    NetworkPromptBroker,
    super::NetworkPromptHandle,
    mpsc::Receiver<HarnessEvent>,
    Arc<Mutex<Option<TurnId>>>,
) {
    let (tx, rx) = mpsc::channel(64);
    let turn = Arc::new(Mutex::new(Some(TurnId::new())));
    let (broker, handle) = NetworkPromptBroker::new(PromptBrokerConfig {
        policy_id: "prompt-egress".into(),
        policy_revision: 2,
        policy_label: Some("Prompted egress".into()),
        prompt_timeout: timeout,
        events: tx,
        latest_turn: Arc::clone(&turn),
    });
    (broker, handle, rx, turn)
}

#[tokio::test]
async fn pre_ready_requests_fail_closed_without_emitting_events() {
    let (broker, _handle, mut rx, _) = setup(Duration::from_secs(5));
    let ip: IpAddr = "93.184.216.34".parse().unwrap();
    let result = broker.request_access(key("bootstrap.example"), &[ip]).await;
    assert!(matches!(result, Err(NetworkError::Denied)));
    assert!(rx.try_recv().is_err());
}

#[tokio::test]
async fn allow_once_is_single_use_and_wakes_coalesced_waiter_to_reprompt() {
    let (broker, handle, mut rx, turn) = setup(Duration::from_secs(5));
    handle.mark_ready();
    let expected_turn = *turn.lock().unwrap();
    let ip: IpAddr = "93.184.216.34".parse().unwrap();

    let first = tokio::spawn({
        let broker = broker.clone();
        async move { broker.request_access(key("api.example"), &[ip]).await }
    });
    let first_event = rx.recv().await.unwrap();
    let HarnessEvent::NetworkPromptRequested {
        request_id: first_id,
        turn_id,
        host,
        ..
    } = first_event
    else {
        panic!("expected NetworkPromptRequested");
    };
    assert_eq!(turn_id, expected_turn);
    assert_eq!(host, "api.example");

    let second = tokio::spawn({
        let broker = broker.clone();
        async move { broker.request_access(key("api.example"), &[ip]).await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    // Coalesced waiter must not emit a duplicate prompt.
    assert!(rx.try_recv().is_err());

    handle
        .respond(first_id, ApprovalDecision::AllowOnce)
        .unwrap();
    assert_eq!(first.await.unwrap().unwrap(), PromptGrant::Once);

    let resolved = rx.recv().await.unwrap();
    assert!(matches!(
        resolved,
        HarnessEvent::NetworkPromptResolved {
            request_id,
            turn_id,
            decision: NetworkPromptOutcome::AllowOnce,
            ..
        } if request_id == first_id && turn_id == expected_turn
    ));

    // Coalesced second waiter must re-prompt with a new request_id.
    let second_event = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .unwrap()
        .unwrap();
    let HarnessEvent::NetworkPromptRequested {
        request_id: second_id,
        ..
    } = second_event
    else {
        panic!("expected second NetworkPromptRequested");
    };
    assert_ne!(second_id, first_id);
    handle.respond(second_id, ApprovalDecision::Deny).unwrap();
    assert!(matches!(second.await.unwrap(), Err(NetworkError::Denied)));
}

#[tokio::test]
async fn allow_session_coalesces_waiters_and_caches_grant() {
    let (broker, handle, mut rx, _) = setup(Duration::from_secs(5));
    handle.mark_ready();
    let ip: IpAddr = "93.184.216.34".parse().unwrap();

    let w1 = tokio::spawn({
        let broker = broker.clone();
        async move { broker.request_access(key("cache.example"), &[ip]).await }
    });
    let HarnessEvent::NetworkPromptRequested { request_id, .. } = rx.recv().await.unwrap() else {
        panic!("expected prompt");
    };
    let w2 = tokio::spawn({
        let broker = broker.clone();
        async move { broker.request_access(key("cache.example"), &[ip]).await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    handle
        .respond(request_id, ApprovalDecision::AllowSession)
        .unwrap();
    assert_eq!(w1.await.unwrap().unwrap(), PromptGrant::Session);
    assert_eq!(w2.await.unwrap().unwrap(), PromptGrant::Session);
    assert!(matches!(
        rx.recv().await.unwrap(),
        HarnessEvent::NetworkPromptResolved {
            decision: NetworkPromptOutcome::AllowSession,
            ..
        }
    ));

    // Subsequent call succeeds immediately without prompting.
    assert_eq!(
        broker
            .request_access(key("cache.example"), &[ip])
            .await
            .unwrap(),
        PromptGrant::Session
    );
    assert!(rx.try_recv().is_err());

    // Responding again to the resolved ID returns PromptNotFound.
    assert!(matches!(
        handle.respond(request_id, ApprovalDecision::Deny),
        Err(NetworkError::PromptNotFound)
    ));
    assert!(matches!(
        handle.respond(RequestId::new(), ApprovalDecision::Deny),
        Err(NetworkError::PromptNotFound)
    ));
}

#[tokio::test]
async fn timeout_shutdown_capacity_and_client_disconnect_drop_guard() {
    let ip: IpAddr = "93.184.216.34".parse().unwrap();

    // 1. Timeout emits TimedOut and fails closed.
    let (broker, handle, mut rx, _) = setup(Duration::from_millis(100));
    handle.mark_ready();
    let err = broker
        .request_access(key("slow.example"), &[ip])
        .await
        .unwrap_err();
    assert!(matches!(err, NetworkError::Timeout));
    let _ = rx.recv().await.unwrap();
    assert!(matches!(
        rx.recv().await.unwrap(),
        HarnessEvent::NetworkPromptResolved {
            decision: NetworkPromptOutcome::TimedOut,
            ..
        }
    ));

    // 2. Client disconnect frees all 16 pending slots and emits Deny immediately.
    let (broker, handle, mut rx, _) = setup(Duration::from_secs(30));
    handle.mark_ready();
    let mut handles = Vec::new();
    for i in 0..16 {
        let broker = broker.clone();
        handles.push(tokio::spawn(async move {
            let _ = broker
                .request_access(key(&format!("h{i}.example")), &[ip])
                .await;
        }));
    }
    for _ in 0..16 {
        assert!(matches!(
            rx.recv().await.unwrap(),
            HarnessEvent::NetworkPromptRequested { .. }
        ));
    }
    // 17th distinct key hits capacity limit.
    assert!(matches!(
        broker.request_access(key("overflow.example"), &[ip]).await,
        Err(NetworkError::Capacity)
    ));
    // Abort all 16 waiters -> RAII WaiterGuard frees every slot and emits Deny.
    for task in handles {
        task.abort();
        let _ = task.await;
    }
    for _ in 0..16 {
        assert!(matches!(
            rx.recv().await.unwrap(),
            HarnessEvent::NetworkPromptResolved {
                decision: NetworkPromptOutcome::Deny,
                ..
            }
        ));
    }
    // Now a fresh key succeeds (no slot leak).
    let fresh = tokio::spawn({
        let broker = broker.clone();
        async move { broker.request_access(key("recovered.example"), &[ip]).await }
    });
    assert!(matches!(
        rx.recv().await.unwrap(),
        HarnessEvent::NetworkPromptRequested { .. }
    ));

    // 3. Shutdown immediately fails closed all pending waiters.
    handle.shutdown();
    assert!(matches!(fresh.await.unwrap(), Err(NetworkError::Denied)));
}

#[tokio::test]
async fn reserved_permit_guarantees_resolution_delivery_under_channel_backpressure() {
    // Channel capacity 2 holds exactly one NetworkPromptRequested plus its reserved NetworkPromptResolved.
    let (tx, mut rx) = mpsc::channel(2);
    let (broker, handle) = NetworkPromptBroker::new(PromptBrokerConfig {
        policy_id: "tight-cap".into(),
        policy_revision: 1,
        policy_label: None,
        prompt_timeout: Duration::from_secs(30),
        events: tx,
        latest_turn: Arc::new(Mutex::new(None)),
    });
    handle.mark_ready();
    let ip: IpAddr = "93.184.216.34".parse().unwrap();

    // First prompt takes slot 1 and reserves slot 2 for its paired resolution event.
    let first = tokio::spawn({
        let broker = broker.clone();
        async move { broker.request_access(key("one.example"), &[ip]).await }
    });
    tokio::time::sleep(Duration::from_millis(20)).await;

    // Second prompt fails closed with Capacity rather than stealing the reserved resolution slot.
    assert!(matches!(
        broker.request_access(key("two.example"), &[ip]).await,
        Err(NetworkError::Capacity)
    ));

    // Drop the first waiter WITHOUT draining rx first -> NetworkPromptResolved MUST still arrive.
    first.abort();
    let _ = first.await;

    let first_event = rx.recv().await.unwrap();
    let HarnessEvent::NetworkPromptRequested { request_id, .. } = first_event else {
        panic!("expected NetworkPromptRequested");
    };
    let second_event = rx.recv().await.unwrap();
    assert!(matches!(
        second_event,
        HarnessEvent::NetworkPromptResolved {
            request_id: resolved_id,
            decision: NetworkPromptOutcome::Deny,
            ..
        } if resolved_id == request_id
    ));
}
