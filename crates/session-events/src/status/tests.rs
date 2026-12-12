use super::apply_observed_event;
use gatehouse_wire::{
    ActorId, CommandId, ExecutionTarget, HarnessCapabilities, HarnessEvent, HarnessKind,
    HarnessOptions, NetworkPromptOutcome, ProfileId, ProviderSessionId, RequestId, ServiceProtocol,
    SessionId, SessionIdentity, SessionStatus, StartSessionEnvelope, StartSessionRequest, TurnId,
};
use mochiba_state::SessionRecord;
use std::collections::BTreeSet;

fn session_with_status(status: &str) -> SessionRecord {
    let id = SessionId::new();
    let owner_id = ActorId::new();
    SessionRecord {
        id,
        owner_id,
        machine_id: "worker".into(),
        start: StartSessionEnvelope {
            actor_id: owner_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: id,
                owner_id,
                profile_id: ProfileId::new(),
                harness: HarnessKind::Claude,
                workspace: "/workspace".into(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options: HarnessOptions::default(),
                assets: vec![],
                allowed_actions: BTreeSet::new(),
            },
        },
        status: status.into(),
        failure_reason: None,
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        credential_requests: vec![],
        profile_credential_requests: vec![],
        remote_assets: vec![],
        remote_asset_credential_requests: vec![],
        external_mcp_servers: vec![],
        external_mcp_credential_requests: vec![],
        inline_catalog_asset_count: 0,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch: None,
        egress_placement: gatehouse_wire::EgressPlacement::default(),
        egress_credential_ids: Vec::new(),
    }
}

fn observed_status(current: &str, event: &HarnessEvent) -> String {
    let mut session = session_with_status(current);
    apply_observed_event(&mut session, event);
    session.status
}

fn prompt_requested(request_id: RequestId, host: &str) -> HarnessEvent {
    HarnessEvent::NetworkPromptRequested {
        request_id,
        turn_id: None,
        host: host.into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        resolved_addresses: vec!["93.184.216.34".into()],
        policy_id: "prompt".into(),
        policy_revision: 1,
        policy_label: None,
        expires_at_unix_ms: 99_999,
        method: None,
        path: None,
        git_host_alias: None,
    }
}

fn prompt_resolved(request_id: RequestId, host: &str) -> HarnessEvent {
    HarnessEvent::NetworkPromptResolved {
        request_id,
        turn_id: None,
        host: host.into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        decision: NetworkPromptOutcome::AllowOnce,
    }
}

#[test]
fn native_turn_events_drive_lifecycle_without_status_events() {
    let ready = HarnessEvent::Ready {
        provider_session_id: ProviderSessionId::parse("native-session").unwrap(),
        capabilities: HarnessCapabilities {
            planning_method: None,
            is_resume_supported: false,
            is_steering_supported: false,
            is_resize_supported: false,
            models: vec![],
        },
    };
    assert_eq!(observed_status("starting", &ready), "ready");
    let output = HarnessEvent::TextDelta {
        turn_id: TurnId::new(),
        text: "hello".into(),
    };
    assert_eq!(observed_status("ready", &output), "running");
    for is_success in [true, false] {
        let completed = HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success,
            summary: None,
        };
        assert_eq!(observed_status("running", &completed), "ready");
        assert_eq!(observed_status("waiting_for_approval", &completed), "ready");
        for terminal in ["completed", "failed", "stopped", "stopping"] {
            assert_eq!(observed_status(terminal, &completed), terminal);
        }
    }
}

#[test]
fn approval_wait_survives_buffered_output_and_errors() {
    let approval = HarnessEvent::ApprovalRequested {
        request_id: RequestId::new(),
        turn_id: None,
        summary: "Allow tool?".into(),
        details: serde_json::Value::Null,
    };
    assert_eq!(
        observed_status("running", &approval),
        "waiting_for_approval"
    );
    for event in [
        HarnessEvent::ToolCompleted {
            turn_id: TurnId::new(),
            tool_id: "tool".into(),
            is_success: true,
            output: None,
        },
        HarnessEvent::TextDelta {
            turn_id: TurnId::new(),
            text: "buffered".into(),
        },
        HarnessEvent::Error {
            code: "turn_error".into(),
            message: "Failed turn".into(),
            is_retryable: false,
        },
    ] {
        assert_eq!(
            observed_status("waiting_for_approval", &event),
            "waiting_for_approval"
        );
        assert_eq!(observed_status("stopped", &event), "stopped");
    }
    assert_eq!(
        observed_status(
            "waiting_for_approval",
            &HarnessEvent::Status {
                status: SessionStatus::Running
            }
        ),
        "running"
    );
    let error = HarnessEvent::Error {
        code: "turn_error".into(),
        message: "Failure".into(),
        is_retryable: false,
    };
    assert_eq!(observed_status("running", &error), "running");
    assert_eq!(
        observed_status(
            "failed",
            &HarnessEvent::Status {
                status: SessionStatus::Ready
            }
        ),
        "failed"
    );
}

#[test]
fn network_prompt_status_tracks_multiple_prompts_and_preserves_waiting_across_turn_events() {
    let mut session = session_with_status("running");
    let p1 = RequestId::new();
    let p2 = RequestId::new();

    apply_observed_event(&mut session, &prompt_requested(p1, "one.example"));
    assert_eq!(session.status, "waiting_for_approval");
    apply_observed_event(&mut session, &prompt_requested(p2, "two.example"));
    assert_eq!(session.pending_network_prompts.len(), 2);

    // Driver status or TurnCompleted must not clear waiting_for_approval while prompts remain.
    apply_observed_event(
        &mut session,
        &HarnessEvent::Status {
            status: SessionStatus::Running,
        },
    );
    assert_eq!(session.status, "waiting_for_approval");
    apply_observed_event(
        &mut session,
        &HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    );
    assert_eq!(session.status, "waiting_for_approval");

    // Resolving p1 while p2 is still pending keeps waiting_for_approval.
    apply_observed_event(&mut session, &prompt_resolved(p1, "one.example"));
    assert_eq!(session.status, "waiting_for_approval");

    // Resolving p2 restores "ready" (reflecting the TurnCompleted that arrived during the wait).
    apply_observed_event(&mut session, &prompt_resolved(p2, "two.example"));
    assert_eq!(session.status, "ready");
    assert!(session.pending_network_prompts.is_empty());
}

#[test]
fn network_prompt_between_turns_restores_ready_and_respects_tool_approval() {
    let mut session = session_with_status("ready");
    let p1 = RequestId::new();
    apply_observed_event(&mut session, &prompt_requested(p1, "idle.example"));
    assert_eq!(session.status, "waiting_for_approval");
    apply_observed_event(&mut session, &prompt_resolved(p1, "idle.example"));
    assert_eq!(session.status, "ready");

    // Concurrent tool approval keeps waiting_for_approval after network prompt resolves.
    let mut mixed = session_with_status("running");
    let p2 = RequestId::new();
    apply_observed_event(
        &mut mixed,
        &HarnessEvent::ApprovalRequested {
            request_id: RequestId::new(),
            turn_id: None,
            summary: "Run tool".into(),
            details: serde_json::Value::Null,
        },
    );
    apply_observed_event(&mut mixed, &prompt_requested(p2, "api.example"));
    apply_observed_event(&mut mixed, &prompt_resolved(p2, "api.example"));
    assert_eq!(mixed.status, "waiting_for_approval");
    apply_observed_event(
        &mut mixed,
        &HarnessEvent::Status {
            status: SessionStatus::Running,
        },
    );
    assert_eq!(mixed.status, "running");
}
