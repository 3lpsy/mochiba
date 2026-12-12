use super::state::*;
use gatehouse_wire::{
    ActorId, ApprovalDecision, EventEnvelope, HarnessCommand, HarnessEvent, NetworkPromptOutcome,
    RequestId, ServiceProtocol, SessionId, SessionStatus, TurnId,
};

#[test]
fn unrelated_completion_keeps_approval_and_own_completion_removes_it() {
    let session = SessionId::new();
    let turn = TurnId::new();
    let id = RequestId::new();
    let mut events = vec![EventEnvelope {
        session_id: session,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::ApprovalRequested {
            request_id: id,
            turn_id: Some(turn),
            summary: "Run tests".into(),
            details: serde_json::json!({"command":"cargo test"}),
        },
    }];
    events.push(EventEnvelope {
        session_id: session,
        sequence: 2,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    });
    assert_eq!(pending(&events).len(), 1);
    events.push(EventEnvelope {
        session_id: session,
        sequence: 3,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::TurnCompleted {
            turn_id: turn,
            is_success: true,
            summary: None,
        },
    });
    assert_eq!(pending(&events), []);
}

fn network_prompt_requested(
    session_id: SessionId,
    sequence: u64,
    request_id: RequestId,
    turn_id: TurnId,
    host: &str,
    policy_label: Option<&str>,
) -> EventEnvelope {
    EventEnvelope {
        session_id,
        sequence,
        emitted_at_unix_ms: sequence,
        event: HarnessEvent::NetworkPromptRequested {
            request_id,
            turn_id: Some(turn_id),
            host: host.into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            resolved_addresses: vec!["104.16.25.34".into()],
            policy_id: "policy-prompt".into(),
            policy_revision: 2,
            policy_label: policy_label.map(str::to_owned),
            expires_at_unix_ms: 61_000,
            method: None,
            path: None,
            git_host_alias: None,
        },
    }
}

#[test]
fn network_prompt_persists_across_turn_completion_and_clears_on_resolution_or_session_end() {
    let session = SessionId::new();
    let turn = TurnId::new();
    let first = RequestId::new();
    let second = RequestId::new();
    let mut events = vec![
        network_prompt_requested(
            session,
            1,
            first,
            turn,
            "registry.npmjs.org",
            Some("Prompted egress"),
        ),
        network_prompt_requested(session, 2, second, turn, "crates.io", None),
        // Unrelated TurnCompleted must not clear pending network prompts.
        EventEnvelope {
            session_id: session,
            sequence: 3,
            emitted_at_unix_ms: 3,
            event: HarnessEvent::TurnCompleted {
                turn_id: TurnId::new(),
                is_success: true,
                summary: None,
            },
        },
    ];
    let items = pending(&events);
    assert_eq!(items.len(), 2);
    assert!(matches!(
        &items[0].kind,
        RequestKind::NetworkAccess {
            host,
            port: 443,
            protocol: ServiceProtocol::Https,
            policy_label: Some(label),
            ..
        } if host == "registry.npmjs.org" && label == "Prompted egress"
    ));

    // Resolving the first clears only the first immediately mid-turn.
    events.push(EventEnvelope {
        session_id: session,
        sequence: 4,
        emitted_at_unix_ms: 4,
        event: HarnessEvent::NetworkPromptResolved {
            request_id: first,
            turn_id: Some(turn),
            host: "registry.npmjs.org".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            decision: NetworkPromptOutcome::AllowOnce,
        },
    });
    let remaining = pending(&events);
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].id, second);

    // Session completion clears any remaining unresolved prompts.
    let mut completed = events.clone();
    completed.push(EventEnvelope {
        session_id: session,
        sequence: 5,
        emitted_at_unix_ms: 5,
        event: HarnessEvent::Status {
            status: SessionStatus::Completed,
        },
    });
    assert_eq!(pending(&completed), []);

    // Timeout resolution also clears the second prompt mid-turn.
    events.push(EventEnvelope {
        session_id: session,
        sequence: 5,
        emitted_at_unix_ms: 5,
        event: HarnessEvent::NetworkPromptResolved {
            request_id: second,
            turn_id: Some(turn),
            host: "crates.io".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            decision: NetworkPromptOutcome::TimedOut,
        },
    });
    assert_eq!(pending(&events), []);
}

#[test]
fn try_begin_request_enforces_single_flight_idempotent_retry_and_answered_lock() {
    let session = SessionId::new();
    let actor = ActorId::new();
    let req_id = RequestId::new();
    let mut requests = Requests::default();
    requests.sessions.insert(
        session,
        vec![Request {
            id: req_id,
            kind: RequestKind::ToolApproval {
                summary: "Run cargo test".into(),
                details: "{}".into(),
            },
        }],
    );

    assert_eq!(
        requests.first_unanswered_request(session).map(|r| r.id),
        Some(req_id)
    );

    let cmd = HarnessCommand::RespondApproval {
        request_id: req_id,
        decision: ApprovalDecision::AllowOnce,
    };
    let first = requests
        .try_begin_request(session, req_id, actor, cmd.clone())
        .expect("first attempt begins");
    assert!(requests.is_in_flight(session, req_id));

    // Rapid duplicate press while in-flight is rejected.
    assert!(
        requests
            .try_begin_request(session, req_id, actor, cmd.clone())
            .is_none()
    );

    // Failed attempt releases in-flight lock; retry reuses the exact same CommandId.
    requests.finish_request(session, req_id, None);
    let retry = requests
        .try_begin_request(session, req_id, actor, cmd.clone())
        .expect("retry begins");
    assert_eq!(retry.command_id, first.command_id);

    // Completing with a label prevents any further re-dispatch.
    requests.finish_request(session, req_id, Some("Allow once".into()));
    assert!(!requests.is_in_flight(session, req_id));
    assert_eq!(requests.first_unanswered_request(session), None);
    assert!(
        requests
            .try_begin_request(session, req_id, actor, cmd)
            .is_none()
    );
}

#[test]
fn cancel_guard_releases_in_flight_on_drop_and_preserves_idempotency() {
    use std::cell::RefCell;
    use std::rc::Rc;

    let session = SessionId::new();
    let actor = ActorId::new();
    let req_id = RequestId::new();
    let shared = Rc::new(RefCell::new(Requests::default()));
    let cmd = HarnessCommand::RespondApproval {
        request_id: req_id,
        decision: ApprovalDecision::AllowOnce,
    };

    let first = shared
        .borrow_mut()
        .try_begin_request(session, req_id, actor, cmd.clone())
        .expect("initial dispatch begins");
    assert!(shared.borrow().is_in_flight(session, req_id));

    // Dropping the guard simulates Dioxus cancelling the spawned task on session unmount.
    {
        let cleanup_ref = Rc::clone(&shared);
        let _guard = CancelGuard::new(move || {
            cleanup_ref
                .borrow_mut()
                .finish_request(session, req_id, None);
        });
    }

    assert!(!shared.borrow().is_in_flight(session, req_id));
    let retry = shared
        .borrow_mut()
        .try_begin_request(session, req_id, actor, cmd)
        .expect("retry after unmount cancellation succeeds");
    assert_eq!(retry.command_id, first.command_id);

    // Disarming after completion must not clear the recorded answer on drop.
    {
        let cleanup_ref = Rc::clone(&shared);
        let guard = CancelGuard::new(move || {
            cleanup_ref
                .borrow_mut()
                .finish_request(session, req_id, None);
        });
        guard.disarm();
        shared
            .borrow_mut()
            .finish_request(session, req_id, Some("Allow once".into()));
    }
    assert_eq!(
        shared
            .borrow()
            .responses
            .get(&(session, req_id))
            .map(String::as_str),
        Some("Allow once")
    );
}

#[test]
fn l7_and_git_ssh_network_prompt_fields_round_trip_through_pending_state() {
    let session = SessionId::new();
    let req_id = RequestId::new();
    let events = vec![EventEnvelope {
        session_id: session,
        sequence: 1,
        emitted_at_unix_ms: 100,
        event: HarnessEvent::NetworkPromptRequested {
            request_id: req_id,
            turn_id: None,
            host: "api.github.com".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            resolved_addresses: vec!["140.82.114.6".into()],
            policy_id: "pol-l7".into(),
            policy_revision: 4,
            policy_label: Some("L7 Egress".into()),
            expires_at_unix_ms: 90_000,
            method: Some("POST".into()),
            path: Some("/repos/org/repo/pulls".into()),
            git_host_alias: Some("git@github.com".into()),
        },
    }];
    let items = pending(&events);
    assert_eq!(items.len(), 1);
    assert!(matches!(
        &items[0].kind,
        RequestKind::NetworkAccess {
            method: Some(m),
            path: Some(p),
            git_host_alias: Some(alias),
            ..
        } if m == "POST" && p == "/repos/org/repo/pulls" && alias == "git@github.com"
    ));
}
