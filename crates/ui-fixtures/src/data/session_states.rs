use gatehouse_wire::{
    EventEnvelope, FollowupDelivery, FollowupRequest, HarnessEvent, HarnessKind, QueuedFollowup,
    ServiceProtocol, SessionStatus,
};
use serde_json::json;

use crate::data::common::{
    CLOCK_EPOCH_MS, CLOCK_EPOCH_SECS, SAMPLE_PROMPT_POLICY_ID, Versioned, actor_id,
    approval_request_id, git_ssh_prompt_request_id, network_prompt_request_id, question_request_id,
    second_command_id, second_session_id, second_turn_id, session_id, turn_id,
};
use crate::data::sessions::{
    MessagePage, SessionDetail, UserMessage, base_events, start_envelope_for,
};

pub fn ended_session_detail() -> Versioned<SessionDetail> {
    Versioned {
        revision: 2,
        value: SessionDetail {
            id: second_session_id(),
            owner_id: actor_id(),
            machine_id: "worker-alpha".to_owned(),
            start: start_envelope_for(second_session_id(), HarnessKind::Codex),
            status: "completed".to_owned(),
            failure_reason: None,
            last_sequence: 4,
        },
    }
}

pub fn ended_session_messages() -> MessagePage {
    let submitted = u64::try_from(CLOCK_EPOCH_MS)
        .unwrap_or(0)
        .saturating_sub(180_000);
    MessagePage {
        items: vec![UserMessage {
            sequence: 1,
            command_id: second_command_id(),
            turn_id: second_turn_id(),
            text: "Check that dist-preview includes index.html, CSS assets, and WASM output."
                .to_owned(),
            images: Vec::new(),
            attachments: Vec::new(),
            submitted_at_unix_ms: submitted,
            delivery_status: "accepted".to_owned(),
            rejection_reason: None,
        }],
        next: None,
    }
}

pub fn ended_session_events() -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let mut events = base_events(second_session_id());
    events.extend([
        EventEnvelope {
            session_id: second_session_id(),
            sequence: 3,
            emitted_at_unix_ms: base_ms.saturating_sub(150_000),
            event: HarnessEvent::TextDelta {
                turn_id: second_turn_id(),
                text: "Verified `dist-preview/` contains `index.html`, `app.css`, and `webui.js`."
                    .to_owned(),
            },
        },
        EventEnvelope {
            session_id: second_session_id(),
            sequence: 4,
            emitted_at_unix_ms: base_ms.saturating_sub(140_000),
            event: HarnessEvent::Status {
                status: SessionStatus::Completed,
            },
        },
    ]);
    events
}

pub fn running_session_events() -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let mut events = base_events(session_id());
    events.extend([
        EventEnvelope {
            session_id: session_id(),
            sequence: 3,
            emitted_at_unix_ms: base_ms.saturating_sub(12_000),
            event: HarnessEvent::ReasoningDelta {
                turn_id: turn_id(),
                text: "Checking remaining fetch call sites before running clippy...".to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 4,
            emitted_at_unix_ms: base_ms.saturating_sub(8_000),
            event: HarnessEvent::ToolStarted {
                turn_id: turn_id(),
                tool_id: "tool-clippy".to_owned(),
                name: "just cargo-ui-clippy".to_owned(),
                summary: Some("Checking 13 web UI crates on wasm32-unknown-unknown".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 5,
            emitted_at_unix_ms: base_ms.saturating_sub(4_000),
            event: HarnessEvent::TextDelta {
                turn_id: turn_id(),
                text:
                    "Running `cargo-ui-clippy` across the web workspace to confirm zero warnings..."
                        .to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 6,
            emitted_at_unix_ms: base_ms.saturating_sub(2_000),
            event: HarnessEvent::Status {
                status: SessionStatus::Running,
            },
        },
    ]);
    events
}

pub fn approval_session_events() -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let mut events = base_events(session_id());
    events.extend([
        EventEnvelope {
            session_id: session_id(),
            sequence: 3,
            emitted_at_unix_ms: base_ms.saturating_sub(14_000),
            event: HarnessEvent::TextDelta {
                turn_id: turn_id(),
                text: "Ready to run the preview bundle build and verify the generated assets."
                    .to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 4,
            emitted_at_unix_ms: base_ms.saturating_sub(10_000),
            event: HarnessEvent::ApprovalRequested {
                request_id: approval_request_id(),
                turn_id: Some(turn_id()),
                summary: "Run shell command: just cargo-ui-build-preview".to_owned(),
                details: json!({
                    "command": "just cargo-ui-build-preview",
                    "cwd": "/srv/workspaces/demo-api"
                }),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 5,
            emitted_at_unix_ms: base_ms.saturating_sub(6_000),
            event: HarnessEvent::UserInputRequested {
                request_id: question_request_id(),
                turn_id: Some(turn_id()),
                prompt:
                    "Should the fixture capture include mobile viewports for every settings page?"
                        .to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 6,
            emitted_at_unix_ms: base_ms.saturating_sub(5_000),
            event: HarnessEvent::NetworkPromptRequested {
                request_id: network_prompt_request_id(),
                turn_id: Some(turn_id()),
                host: "registry.npmjs.org".to_owned(),
                port: 443,
                protocol: ServiceProtocol::Https,
                resolved_addresses: vec!["104.16.25.34".to_owned()],
                policy_id: SAMPLE_PROMPT_POLICY_ID.to_owned(),
                policy_revision: 3,
                policy_label: Some("Prompted egress".to_owned()),
                expires_at_unix_ms: base_ms.saturating_add(55_000),
                method: Some("GET".to_owned()),
                path: Some("/@scope/package".to_owned()),
                git_host_alias: None,
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 7,
            emitted_at_unix_ms: base_ms.saturating_sub(4_500),
            event: HarnessEvent::NetworkPromptRequested {
                request_id: git_ssh_prompt_request_id(),
                turn_id: Some(turn_id()),
                host: "git.example.invalid".to_owned(),
                port: 22,
                protocol: ServiceProtocol::GitSsh,
                resolved_addresses: vec!["203.0.113.42".to_owned()],
                policy_id: SAMPLE_PROMPT_POLICY_ID.to_owned(),
                policy_revision: 3,
                policy_label: Some("Prompted egress".to_owned()),
                expires_at_unix_ms: base_ms.saturating_add(58_000),
                method: None,
                path: None,
                git_host_alias: Some("forgejo-prod".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 8,
            emitted_at_unix_ms: base_ms.saturating_sub(4_000),
            event: HarnessEvent::Status {
                status: SessionStatus::WaitingForApproval,
            },
        },
    ]);
    events
}

pub fn running_session_followups() -> Vec<QueuedFollowup> {
    vec![QueuedFollowup {
        delivery: FollowupDelivery::Queued,
        request: FollowupRequest {
            id: second_command_id(),
            text: "Capture desktop and mobile previews once clippy completes.".to_owned(),
            due_at: CLOCK_EPOCH_SECS + 120,
            repeat_seconds: None,
        },
        session: session_id(),
        next_at: CLOCK_EPOCH_SECS + 120,
        command_id: second_command_id(),
        turn_id: second_turn_id(),
    }]
}
