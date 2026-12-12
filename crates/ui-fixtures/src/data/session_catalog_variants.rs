//! Catalog and follow-up variants for session lifecycle coverage scenarios.

use gatehouse_wire::{
    FollowupDelivery, FollowupRequest, HarnessKind, QueuedFollowup, ThreadSection,
};

use crate::data::common::{
    CLOCK_EPOCH_SECS, Catalog, Document, actor_id, command_id, fourth_session_id, profile_id,
    second_command_id, second_session_id, second_turn_id, session_id, third_command_id,
    third_session_id, third_turn_id, turn_id,
};
use crate::data::session_models::SessionSummary;
use crate::data::sessions::sessions_catalog;

pub fn sessions_catalog_with_ready_target() -> Catalog<SessionSummary> {
    let mut catalog = sessions_catalog(true);
    catalog.items.push(Document {
        id: fourth_session_id().to_string(),
        revision: 1,
        value: SessionSummary {
            id: fourth_session_id(),
            owner_id: actor_id(),
            machine_id: "worker-beta".to_owned(),
            profile_id: profile_id(),
            harness: HarnessKind::Claude,
            workspace: "/srv/workspaces/demo-api".to_owned(),
            workspace_label: Some("demo-api".to_owned()),
            status: "ready".to_owned(),
            last_sequence: 1,
            end_status: None,
            title: "Fresh restore target".to_owned(),
            archived: false,
            section: ThreadSection::Active,
            project: "demo-api".to_owned(),
            parent_session_id: None,
            spawn_depth: 0,
            spawned_by_agent: false,
        },
    });
    catalog
}

pub fn sessions_catalog_ending() -> Catalog<SessionSummary> {
    let mut catalog = sessions_catalog(true);
    for doc in &mut catalog.items {
        if doc.value.id == session_id() {
            doc.value.end_status = Some("ending");
        } else if doc.value.id == second_session_id() {
            doc.value.end_status = Some("retry_required");
        }
    }
    catalog
}

pub fn diverse_followups() -> Vec<QueuedFollowup> {
    vec![
        QueuedFollowup {
            delivery: FollowupDelivery::Queued,
            request: FollowupRequest {
                id: command_id(),
                text: "Run clippy after current turn.".to_owned(),
                due_at: 0,
                repeat_seconds: None,
            },
            session: session_id(),
            next_at: 0,
            command_id: command_id(),
            turn_id: turn_id(),
        },
        QueuedFollowup {
            delivery: FollowupDelivery::Dispatched {
                target: session_id(),
                sent_at: CLOCK_EPOCH_SECS.saturating_sub(30),
            },
            request: FollowupRequest {
                id: second_command_id(),
                text: "Hourly status check on preview suite.".to_owned(),
                due_at: CLOCK_EPOCH_SECS + 3_600,
                repeat_seconds: Some(3_600),
            },
            session: session_id(),
            next_at: CLOCK_EPOCH_SECS + 3_600,
            command_id: second_command_id(),
            turn_id: second_turn_id(),
        },
        QueuedFollowup {
            delivery: FollowupDelivery::Rejected,
            request: FollowupRequest {
                id: third_command_id(),
                text: "Push release tag automatically.".to_owned(),
                due_at: CLOCK_EPOCH_SECS + 120,
                repeat_seconds: None,
            },
            session: session_id(),
            next_at: CLOCK_EPOCH_SECS + 120,
            command_id: third_command_id(),
            turn_id: third_turn_id(),
        },
    ]
}

pub fn archived_session_doc() -> Document<SessionSummary> {
    Document {
        id: third_session_id().to_string(),
        revision: 1,
        value: SessionSummary {
            id: third_session_id(),
            owner_id: actor_id(),
            machine_id: "worker-beta".to_owned(),
            profile_id: profile_id(),
            harness: HarnessKind::OpenCode,
            workspace: "/srv/workspaces/demo-api".to_owned(),
            workspace_label: Some("demo-api".to_owned()),
            status: "completed".to_owned(),
            last_sequence: 2,
            end_status: Some("ended"),
            title: "Archived prototype exploration".to_owned(),
            archived: true,
            section: ThreadSection::Settled,
            project: "demo-api".to_owned(),
            parent_session_id: None,
            spawn_depth: 0,
            spawned_by_agent: false,
        },
    }
}
