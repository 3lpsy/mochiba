use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    ApprovalPolicy, Effort, EventEnvelope, ExecutionTarget, HarnessCapabilities, HarnessEvent,
    HarnessKind, HarnessOptions, PlanningMethod, ProviderSessionId, QueuedFollowup, SessionAction,
    SessionId, SessionIdentity, SessionStatus, StartSessionEnvelope, StartSessionRequest,
    ThreadSection,
};

use crate::data::common::{
    CLOCK_EPOCH_MS, Catalog, Document, Versioned, actor_id, command_id, profile_id,
    second_session_id, session_id, turn_id,
};
use crate::data::session_catalog_variants::archived_session_doc;
pub use crate::data::session_models::{MessagePage, SessionDetail, SessionSummary, UserMessage};

pub fn sessions_catalog(populated: bool) -> Catalog<SessionSummary> {
    let items = if populated {
        vec![
            Document {
                id: session_id().to_string(),
                revision: 5,
                value: SessionSummary {
                    id: session_id(),
                    owner_id: actor_id(),
                    machine_id: "worker-alpha".to_owned(),
                    profile_id: profile_id(),
                    harness: HarnessKind::Claude,
                    workspace: "/srv/workspaces/demo-api".to_owned(),
                    workspace_label: Some("demo-api".to_owned()),
                    status: "ready".to_owned(),
                    last_sequence: 7,
                    end_status: None,
                    title: "Align browser API transport".to_owned(),
                    archived: false,
                    section: ThreadSection::Active,
                    project: "demo-api".to_owned(),
                    parent_session_id: None,
                    spawn_depth: 0,
                    spawned_by_agent: false,
                },
            },
            Document {
                id: second_session_id().to_string(),
                revision: 2,
                value: SessionSummary {
                    id: second_session_id(),
                    owner_id: actor_id(),
                    machine_id: "worker-alpha".to_owned(),
                    profile_id: profile_id(),
                    harness: HarnessKind::Codex,
                    workspace: "/srv/workspaces/demo-api".to_owned(),
                    workspace_label: Some("demo-api".to_owned()),
                    status: "completed".to_owned(),
                    last_sequence: 4,
                    end_status: Some("ended"),
                    title: "Audit preview bundle layout".to_owned(),
                    archived: false,
                    section: ThreadSection::Settled,
                    project: "demo-api".to_owned(),
                    parent_session_id: None,
                    spawn_depth: 0,
                    spawned_by_agent: false,
                },
            },
            archived_session_doc(),
        ]
    } else {
        Vec::new()
    };
    Catalog { items, next: None }
}

pub(crate) fn start_envelope_for(id: SessionId, harness: HarnessKind) -> StartSessionEnvelope {
    StartSessionEnvelope {
        actor_id: actor_id(),
        idempotency_key: command_id(),
        request: StartSessionRequest {
            session_id: id,
            owner_id: actor_id(),
            profile_id: profile_id(),
            harness,
            workspace: "/srv/workspaces/demo-api".to_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                provider_id: Some("anthropic".to_owned()),
                model: Some("claude-sonnet-4".to_owned()),
                approval_policy: ApprovalPolicy::OnRequest,
                allowed_approval_policies: BTreeSet::from([
                    ApprovalPolicy::OnRequest,
                    ApprovalPolicy::Never,
                ]),
                ..HarnessOptions::default()
            },
            assets: Vec::new(),
            allowed_actions: BTreeSet::from([
                SessionAction::Start,
                SessionAction::SendInput,
                SessionAction::Observe,
                SessionAction::BrowseFiles,
                SessionAction::CreateFiles,
                SessionAction::WriteFiles,
                SessionAction::DeleteFiles,
                SessionAction::Terminal,
                SessionAction::RespondApproval,
                SessionAction::Interrupt,
                SessionAction::Terminate,
            ]),
        },
    }
}

pub fn session_detail() -> Versioned<SessionDetail> {
    Versioned {
        revision: 5,
        value: SessionDetail {
            id: session_id(),
            owner_id: actor_id(),
            machine_id: "worker-alpha".to_owned(),
            start: start_envelope_for(session_id(), HarnessKind::Claude),
            status: "ready".to_owned(),
            failure_reason: None,
            last_sequence: 7,
        },
    }
}

pub fn session_messages() -> MessagePage {
    let submitted = u64::try_from(CLOCK_EPOCH_MS)
        .unwrap_or(0)
        .saturating_sub(60_000);
    MessagePage {
        items: vec![UserMessage {
            sequence: 1,
            command_id: command_id(),
            turn_id: turn_id(),
            text: "Move HTTP fetch calls behind the shared Transport trait and verify unit tests."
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

pub(crate) fn base_events(id: SessionId) -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    vec![
        EventEnvelope {
            session_id: id,
            sequence: 1,
            emitted_at_unix_ms: base_ms.saturating_sub(58_000),
            event: HarnessEvent::Ready {
                provider_session_id: ProviderSessionId::parse("prov-sess-01")
                    .expect("valid provider session id"),
                capabilities: HarnessCapabilities {
                    planning_method: Some(PlanningMethod::PermissionMode),
                    is_resume_supported: true,
                    is_steering_supported: true,
                    is_resize_supported: true,
                    models: vec!["claude-sonnet-4".to_owned(), "claude-opus-4".to_owned()],
                },
            },
        },
        EventEnvelope {
            session_id: id,
            sequence: 2,
            emitted_at_unix_ms: base_ms.saturating_sub(55_000),
            event: HarnessEvent::ControlsAvailable {
                model_efforts: BTreeMap::from([(
                    "claude-sonnet-4".to_owned(),
                    vec![Effort::Low, Effort::Medium, Effort::High],
                )]),
                approval_policies: vec![ApprovalPolicy::OnRequest, ApprovalPolicy::Never],
            },
        },
    ]
}

pub fn session_events() -> Vec<EventEnvelope> {
    let base_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let mut events = base_events(session_id());
    events.extend([
        EventEnvelope {
            session_id: session_id(),
            sequence: 3,
            emitted_at_unix_ms: base_ms.saturating_sub(45_000),
            event: HarnessEvent::ToolStarted {
                turn_id: turn_id(),
                tool_id: "tool-cargo-test".to_owned(),
                name: "cargo test -p mochiba-apiclient".to_owned(),
                summary: Some("Running 18 transport and boundary validation tests".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 4,
            emitted_at_unix_ms: base_ms.saturating_sub(36_000),
            event: HarnessEvent::ToolCompleted {
                turn_id: turn_id(),
                tool_id: "tool-cargo-test".to_owned(),
                is_success: true,
                output: Some("test result: ok. 18 passed; 0 failed; 0 ignored".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 5,
            emitted_at_unix_ms: base_ms.saturating_sub(25_000),
            event: HarnessEvent::TextDelta {
                turn_id: turn_id(),
                text: concat!(
                    "Moved browser fetch calls onto the shared `Transport` trait:\n\n",
                    "- Extracted `ApiClient` into `crates/apiclient` for native and WASM targets\n",
                    "- Mounted `ApiProvider` around `AuthShell` in `webui/app`\n\n",
                    "```rust\n",
                    "let client = api.browser_client(Some(csrf_token));\n",
                    "let state = client.me().await?;\n",
                    "```"
                )
                .to_owned(),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 6,
            emitted_at_unix_ms: base_ms.saturating_sub(18_000),
            event: HarnessEvent::TurnCompleted {
                turn_id: turn_id(),
                is_success: true,
                summary: Some("All 18 API client tests pass.".to_owned()),
            },
        },
        EventEnvelope {
            session_id: session_id(),
            sequence: 7,
            emitted_at_unix_ms: base_ms.saturating_sub(15_000),
            event: HarnessEvent::Status {
                status: SessionStatus::Ready,
            },
        },
    ]);
    events
}

pub fn session_followups() -> Vec<QueuedFollowup> {
    Vec::new()
}
