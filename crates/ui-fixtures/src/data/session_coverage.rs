//! Rich transcript and lifecycle variants for full UI coverage scenarios.

use gatehouse_wire::{
    EventEnvelope, HarnessEvent, HarnessKind, NetworkPromptOutcome, ServiceProtocol, SessionStatus,
};

use crate::data::common::{
    CLOCK_EPOCH_MS, SAMPLE_PROMPT_POLICY_ID, Versioned, actor_id, command_id,
    resolved_network_prompt_request_id, second_command_id, session_id, third_command_id,
    third_turn_id, turn_id,
};
use crate::data::session_models::{MessagePage, SessionDetail, UserMessage};
use crate::data::sessions::{base_events, start_envelope_for};

pub fn session_starting_detail() -> Versioned<SessionDetail> {
    Versioned {
        revision: 1,
        value: SessionDetail {
            id: session_id(),
            owner_id: actor_id(),
            machine_id: "worker-alpha".to_owned(),
            start: start_envelope_for(session_id(), HarnessKind::Claude),
            status: "starting".to_owned(),
            failure_reason: None,
            last_sequence: 0,
        },
    }
}

pub fn session_failed_detail() -> Versioned<SessionDetail> {
    Versioned {
        revision: 1,
        value: SessionDetail {
            id: session_id(),
            owner_id: actor_id(),
            machine_id: "worker-alpha".to_owned(),
            start: start_envelope_for(session_id(), HarnessKind::Claude),
            status: "failed".to_owned(),
            failure_reason: Some(
                "Orchestrator worker-alpha could not launch the Claude runtime container."
                    .to_owned(),
            ),
            last_sequence: 0,
        },
    }
}

pub fn session_rich_messages() -> MessagePage {
    let base = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    MessagePage {
        items: vec![
            UserMessage {
                sequence: 1,
                command_id: command_id(),
                turn_id: turn_id(),
                text: "Verify the transport refactor and propose a rollout plan.".to_owned(),
                images: Vec::new(),
                attachments: Vec::new(),
                submitted_at_unix_ms: base.saturating_sub(90_000),
                delivery_status: "accepted".to_owned(),
                rejection_reason: None,
            },
            UserMessage {
                sequence: 2,
                command_id: second_command_id(),
                turn_id: turn_id(),
                text: "Include a table summarizing crate boundaries.".to_owned(),
                images: Vec::new(),
                attachments: Vec::new(),
                submitted_at_unix_ms: base.saturating_sub(82_000),
                delivery_status: "accepted".to_owned(),
                rejection_reason: None,
            },
            UserMessage {
                sequence: 3,
                command_id: third_command_id(),
                turn_id: third_turn_id(),
                text: "Run integration tests against staging.".to_owned(),
                images: Vec::new(),
                attachments: Vec::new(),
                submitted_at_unix_ms: base.saturating_sub(20_000),
                delivery_status: "rejected".to_owned(),
                rejection_reason: Some(
                    "Turn rejected because the previous tool call failed.".to_owned(),
                ),
            },
        ],
        next: None,
    }
}

pub fn session_rich_events() -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let mut events = base_events(session_id());
    events.extend([
        EventEnvelope {
            session_id: session_id(),
            sequence: 3,
            emitted_at_unix_ms: base_ms.saturating_sub(70_000),
            event: HarnessEvent::ToolStarted {
                turn_id: turn_id(),
                tool_id: "tool-clippy-fail".to_owned(),
                name: "cargo clippy --workspace".to_owned(),
                summary: Some("Checking pedantic lints".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 4,
            emitted_at_unix_ms: base_ms.saturating_sub(62_000),
            event: HarnessEvent::ToolCompleted {
                turn_id: turn_id(),
                tool_id: "tool-clippy-fail".to_owned(),
                is_success: false,
                output: Some("error: unused import `Transport` in webui/api/src/lib.rs".to_owned()),
            },
        },
    ]);
    events.extend(resolved_network_prompt_events(base_ms));
    events.extend([
        EventEnvelope {
            session_id: session_id(),
            sequence: 7,
            emitted_at_unix_ms: base_ms.saturating_sub(50_000),
            event: HarnessEvent::TextDelta {
                turn_id: turn_id(),
                text: concat!(
                    "### Transport summary\n\n",
                    "| Crate | Role | Status |\n",
                    "| --- | --- | --- |\n",
                    "| `apiclient` | Shared trait | Ready |\n",
                    "| `webui/api` | Typed calls | ~~Draft~~ Verified |\n\n",
                    "- [x] Extract `HttpTransport`\n",
                    "- [ ] Resolve clippy warning\n\n",
                    "> See [design doc](https://docs.example.invalid/transport) for details."
                )
                .to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 8,
            emitted_at_unix_ms: base_ms.saturating_sub(42_000),
            event: HarnessEvent::PlanProposed {
                turn_id: turn_id(),
                text: "1. Remove unused import.\n2. Re-run `just cargo-ui-clippy`.\n3. Capture screenshots.".to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 9,
            emitted_at_unix_ms: base_ms.saturating_sub(35_000),
            event: HarnessEvent::TurnCompleted {
                turn_id: turn_id(),
                is_success: false,
                summary: Some("Clippy failed with 1 warning.".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 10,
            emitted_at_unix_ms: base_ms.saturating_sub(25_000),
            event: HarnessEvent::Error {
                code: "runtime_error".to_owned(),
                message: "Orchestrator reported a transient tool execution failure.".to_owned(),
                is_retryable: true,
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 11,
            emitted_at_unix_ms: base_ms.saturating_sub(15_000),
            event: HarnessEvent::Status {
                status: SessionStatus::Ready,
            },
        },
    ]);
    events
}

fn resolved_network_prompt_events(base_ms: u64) -> [EventEnvelope; 2] {
    [
        EventEnvelope {
            session_id: session_id(),
            sequence: 5,
            emitted_at_unix_ms: base_ms.saturating_sub(56_000),
            event: HarnessEvent::NetworkPromptRequested {
                request_id: resolved_network_prompt_request_id(),
                turn_id: Some(turn_id()),
                host: "crates.io".to_owned(),
                port: 443,
                protocol: ServiceProtocol::Https,
                resolved_addresses: vec!["13.224.2.1".to_owned()],
                policy_id: SAMPLE_PROMPT_POLICY_ID.to_owned(),
                policy_revision: 3,
                policy_label: Some("Prompted egress".to_owned()),
                expires_at_unix_ms: base_ms.saturating_add(4_000),
                method: None,
                path: None,
                git_host_alias: None,
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 6,
            emitted_at_unix_ms: base_ms.saturating_sub(54_000),
            event: HarnessEvent::NetworkPromptResolved {
                request_id: resolved_network_prompt_request_id(),
                turn_id: Some(turn_id()),
                host: "crates.io".to_owned(),
                port: 443,
                protocol: ServiceProtocol::Https,
                decision: NetworkPromptOutcome::AllowSession,
            },
        },
    ]
}
