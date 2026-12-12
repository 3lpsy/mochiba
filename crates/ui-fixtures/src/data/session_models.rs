use gatehouse_wire::{
    ActorId, CommandId, HarnessKind, ProfileId, SessionId, StartSessionEnvelope, ThreadSection,
    TurnId,
};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct SessionSummary {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub profile_id: ProfileId,
    pub harness: HarnessKind,
    pub workspace: String,
    pub workspace_label: Option<String>,
    pub status: String,
    pub last_sequence: u64,
    pub end_status: Option<&'static str>,
    pub title: String,
    pub archived: bool,
    pub section: ThreadSection,
    pub project: String,
    pub parent_session_id: Option<SessionId>,
    pub spawn_depth: u8,
    pub spawned_by_agent: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionDetail {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub start: StartSessionEnvelope,
    pub status: String,
    pub failure_reason: Option<String>,
    pub last_sequence: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct UserMessage {
    pub sequence: u64,
    pub command_id: CommandId,
    pub turn_id: TurnId,
    pub text: String,
    pub images: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<gatehouse_wire::MessageAttachment>,
    pub submitted_at_unix_ms: u64,
    pub delivery_status: String,
    pub rejection_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MessagePage {
    pub items: Vec<UserMessage>,
    pub next: Option<u64>,
}
