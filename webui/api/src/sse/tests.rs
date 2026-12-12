use gatehouse_wire::{
    ActorId, CommandId, EventEnvelope, HarnessEvent, HarnessKind, ProfileId, RequestId, SessionId,
    SessionStatus, ThreadSection, TurnId,
};

use super::{
    CatalogStreamItem, SessionStreamItem, StreamFallback, StreamMode, TerminalStreamItem,
    backoff_ms, catalog_stream_url, parse_catalog_frame, parse_session_frame, parse_terminal_frame,
    session_stream_url, terminal_stream_url,
};
use crate::{Document, SessionSummary, TerminalChunk, UserMessage};

#[test]
fn stream_urls_format_cursors_and_paths() {
    let session = SessionId::new();
    let terminal = RequestId::new();
    assert_eq!(
        session_stream_url(session, 42, 7),
        format!("/api/v1/sessions/{session}/stream?after_sequence=42&after_message=7")
    );
    assert_eq!(catalog_stream_url(), "/api/v1/sessions/stream");
    assert_eq!(
        terminal_stream_url(session, terminal, 19),
        format!("/api/v1/sessions/{session}/terminals/{terminal}/stream?after=19")
    );
}

#[test]
fn parse_session_frames_handles_all_canonical_events_and_errors() {
    let session = SessionId::new();
    let command = CommandId::new();
    let turn = TurnId::new();
    let env = EventEnvelope {
        session_id: session,
        sequence: 5,
        emitted_at_unix_ms: 1000,
        event: HarnessEvent::Status {
            status: SessionStatus::Running,
        },
    };
    let parsed = parse_session_frame("session_event", &serde_json::to_string(&env).unwrap())
        .expect("valid session_event");
    assert_eq!(parsed, Some(SessionStreamItem::Event(env)));

    let msg = UserMessage {
        sequence: 2,
        command_id: command,
        turn_id: turn,
        text: "hello".into(),
        images: Vec::new(),
        attachments: Vec::new(),
        submitted_at_unix_ms: 1001,
        delivery_status: "accepted".into(),
        rejection_reason: None,
    };
    let parsed = parse_session_frame("message", &serde_json::to_string(&msg).unwrap())
        .expect("valid message");
    assert_eq!(parsed, Some(SessionStreamItem::Message(msg)));

    let status_json = serde_json::json!({
        "sequence": 2,
        "command_id": command,
        "delivery_status": "rejected",
        "rejection_reason": "Worker unavailable",
    });
    assert_eq!(
        parse_session_frame("message_status", &status_json.to_string()).unwrap(),
        Some(SessionStreamItem::MessageStatus {
            sequence: 2,
            command_id: command,
            delivery_status: "rejected".into(),
            rejection_reason: Some("Worker unavailable".into()),
        })
    );

    let session_status_json = serde_json::json!({
        "status": "failed",
        "failure_reason": "Harness crashed",
        "last_sequence": 5,
        "end_status": "ended",
    });
    assert_eq!(
        parse_session_frame("session_status", &session_status_json.to_string()).unwrap(),
        Some(SessionStreamItem::Status {
            status: "failed".into(),
            failure_reason: Some("Harness crashed".into()),
            last_sequence: 5,
            end_status: Some("ended".into()),
        })
    );

    assert_eq!(
        parse_session_frame("resync", r#"{"reason":"lagged"}"#).unwrap(),
        Some(SessionStreamItem::Resync)
    );
    assert_eq!(
        parse_session_frame("revoked", r#"{"reason":"unauthorized"}"#).unwrap(),
        Some(SessionStreamItem::Revoked)
    );
    assert_eq!(parse_session_frame("unknown_event", "{}").unwrap(), None);
    assert!(parse_session_frame("session_event", "not-json").is_err());
}

#[test]
fn parse_catalog_frames_handles_upsert_remove_resync_revoked_and_errors() {
    let session = SessionId::new();
    let doc = Document {
        id: session.to_string(),
        revision: 4,
        value: SessionSummary {
            id: session,
            owner_id: ActorId::new(),
            machine_id: "worker-1".into(),
            profile_id: ProfileId::new(),
            harness: HarnessKind::Claude,
            workspace: "/work".into(),
            workspace_label: Some("repo".into()),
            status: "running".into(),
            last_sequence: 9,
            end_status: None,
            title: "Stream test".into(),
            archived: false,
            section: ThreadSection::Active,
            project: String::new(),
            parent_session_id: None,
            spawn_depth: 0,
            spawned_by_agent: false,
        },
    };
    let parsed = parse_catalog_frame("catalog_upsert", &serde_json::to_string(&doc).unwrap())
        .expect("valid catalog_upsert");
    assert_eq!(parsed, Some(CatalogStreamItem::Upsert(Box::new(doc))));

    let remove_json = serde_json::json!({ "id": session });
    assert_eq!(
        parse_catalog_frame("catalog_remove", &remove_json.to_string()).unwrap(),
        Some(CatalogStreamItem::Remove { id: session })
    );
    assert_eq!(
        parse_catalog_frame("resync", r#"{"reason":"refresh"}"#).unwrap(),
        Some(CatalogStreamItem::Resync)
    );
    assert_eq!(
        parse_catalog_frame("revoked", r#"{"reason":"unauthorized"}"#).unwrap(),
        Some(CatalogStreamItem::Revoked)
    );
    assert_eq!(parse_catalog_frame("other", "{}").unwrap(), None);
    assert!(parse_catalog_frame("catalog_upsert", "{bad").is_err());
}

#[test]
fn parse_terminal_frames_handles_output_state_resync_revoked_and_errors() {
    let chunk = TerminalChunk {
        sequence: 12,
        bytes: b"hello\r\n".to_vec(),
    };
    let parsed = parse_terminal_frame("terminal_output", &serde_json::to_string(&chunk).unwrap())
        .expect("valid terminal_output");
    assert_eq!(parsed, Some(TerminalStreamItem::Output(chunk)));

    let state_json = serde_json::json!({
        "is_running": false,
        "is_closed": true,
        "next": 12,
        "history_lost": true,
    });
    assert_eq!(
        parse_terminal_frame("terminal_state", &state_json.to_string()).unwrap(),
        Some(TerminalStreamItem::State {
            is_running: false,
            is_closed: true,
            next: 12,
            history_lost: true,
        })
    );
    assert_eq!(
        parse_terminal_frame("resync", r#"{"reason":"lagged"}"#).unwrap(),
        Some(TerminalStreamItem::Resync)
    );
    assert_eq!(
        parse_terminal_frame("revoked", r#"{"reason":"unauthorized"}"#).unwrap(),
        Some(TerminalStreamItem::Revoked)
    );
    assert_eq!(parse_terminal_frame("ignored", "{}").unwrap(), None);
    assert!(parse_terminal_frame("terminal_output", "[]").is_err());
}

#[test]
fn stream_fallback_transitions_and_caps_backoff() {
    assert_eq!(backoff_ms(1), 1_000);
    assert_eq!(backoff_ms(2), 2_000);
    assert_eq!(backoff_ms(3), 4_000);
    assert_eq!(backoff_ms(4), 8_000);
    assert_eq!(backoff_ms(5), 15_000);
    assert_eq!(backoff_ms(99), 15_000);

    let mut fallback = StreamFallback::new();
    assert_eq!(fallback.mode(), StreamMode::Connecting);
    assert!(!fallback.mode().is_transport_error_visible());

    fallback.on_open();
    assert_eq!(fallback.mode(), StreamMode::Live);
    assert!(fallback.is_live());

    assert_eq!(fallback.on_error(), 1_000);
    assert_eq!(
        fallback.mode(),
        StreamMode::FallbackPolling {
            consecutive_errors: 1,
            next_retry_ms: 1_000,
        }
    );
    assert!(!fallback.is_retry_due(500));
    assert!(fallback.is_retry_due(500));

    fallback.begin_reconnect();
    assert_eq!(fallback.mode(), StreamMode::Connecting);
    // Immediate reconnect failure advances backoff rather than resetting to 1s.
    assert_eq!(fallback.on_error(), 2_000);
    assert_eq!(fallback.on_error(), 4_000);
    assert_eq!(fallback.on_error(), 8_000);
    assert_eq!(fallback.on_error(), 15_000);
    assert_eq!(fallback.on_error(), 15_000);

    // Opening cleanly resets the backoff schedule.
    fallback.on_open();
    assert!(fallback.is_live());
    assert_eq!(fallback.on_error(), 1_000);
}

#[test]
fn egress_stream_urls_and_frame_parsing_cover_events_resync_and_filters() {
    use gatehouse_wire::{
        EgressPlacement, EgressTrafficDecision, EgressTrafficEvent, ServiceProtocol,
    };

    use super::{
        EgressStreamItem, global_network_traffic_stream_url, parse_egress_frame,
        session_network_stream_url,
    };
    use crate::GlobalTrafficFilter;

    let session = SessionId::new();
    assert_eq!(
        session_network_stream_url(session, None),
        format!("/api/v1/sessions/{session}/network/stream")
    );
    assert_eq!(
        session_network_stream_url(session, Some("ev-1&x=2")),
        format!("/api/v1/sessions/{session}/network/stream?after=ev-1%26x%3D2")
    );

    assert_eq!(
        global_network_traffic_stream_url(&GlobalTrafficFilter::default()),
        "/api/v1/network/traffic/stream"
    );
    let filtered = global_network_traffic_stream_url(&GlobalTrafficFilter {
        after_event_id: Some("ev-9".into()),
        session_id: Some(session),
        machine_id: Some("worker-1".into()),
        host: Some("api.github.com".into()),
        decision: Some(EgressTrafficDecision::PlaceholderLeakBlocked),
    });
    assert!(filtered.starts_with("/api/v1/network/traffic/stream?"));
    assert!(filtered.contains("after=ev-9"));
    assert!(filtered.contains(&format!("session_id={session}")));
    assert!(filtered.contains("machine_id=worker-1"));
    assert!(filtered.contains("host=api.github.com"));
    assert!(filtered.contains("decision=placeholder_leak_blocked"));

    let event = EgressTrafficEvent {
        event_id: "evt-100".into(),
        session_id: session,
        timestamp_unix_ms: 1_781_533_800_000,
        host: "api.github.com".into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        method: Some("POST".into()),
        path: Some("/repos/org/repo/pulls".into()),
        decision: EgressTrafficDecision::Injected,
        matched_rule_id: Some("rule-gh".into()),
        matched_rule_label: Some("GitHub API".into()),
        credential_slot: Some("github_token".into()),
        status_code: Some(201),
        bytes_sent: 512,
        bytes_received: 2048,
        latency_ms: 42,
        reason: None,
        ssh_user: None,
        ssh_key_fingerprint: None,
        placement: EgressPlacement::Gatehouse,
    };
    let json = serde_json::to_string(&event).unwrap();
    assert_eq!(
        parse_egress_frame("egress_traffic", &json).unwrap(),
        Some(EgressStreamItem::Traffic(Box::new(event.clone())))
    );
    assert_eq!(
        parse_egress_frame("traffic", &json).unwrap(),
        Some(EgressStreamItem::Traffic(Box::new(event)))
    );
    assert_eq!(
        parse_egress_frame("resync", "{}").unwrap(),
        Some(EgressStreamItem::Resync)
    );
    assert_eq!(
        parse_egress_frame("revoked", "{}").unwrap(),
        Some(EgressStreamItem::Revoked)
    );
    assert_eq!(parse_egress_frame("other", "{}").unwrap(), None);
    assert!(parse_egress_frame("egress_traffic", "{bad").is_err());
}
