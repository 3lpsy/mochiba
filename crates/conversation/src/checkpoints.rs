use gatehouse_wire::{SessionId, TurnId};
use serde::{Deserialize, Serialize};

/// A gateway event sequence fixes the history boundary across worker restarts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCheckpoint {
    pub session_id: SessionId,
    pub turn_id: TurnId,
    pub sequence: u64,
    pub created_at_unix_ms: u64,
    pub has_workspace_changeset: bool,
    #[serde(default)]
    pub prior: Option<ConversationBoundary>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversationBoundary {
    pub root: SessionId,
    pub cursor: u64,
    pub last_event: u64,
    pub last_message: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckpointPage {
    pub items: Vec<TurnCheckpoint>,
    pub next: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreScope {
    Conversation,
    ConversationAndFiles,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreCheckpoint {
    pub destination: SessionId,
    pub scope: RestoreScope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestoredHistory {
    pub checkpoint: TurnCheckpoint,
    pub items: Vec<super::HistoryEntry>,
    pub next: Option<u64>,
}

/// A new worker takes admission independently. The client keeps these IDs across retries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkCheckpoint {
    pub destination: SessionId,
    pub launch_id: gatehouse_wire::CommandId,
    #[serde(default)]
    pub is_review: bool,
    pub machine_id: String,
    pub scope: RestoreScope,
    #[serde(default)]
    pub target: Option<super::AgentTarget>,
    #[serde(default)]
    pub workspace_path: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RevertThread {
    pub expected_active: SessionId,
    pub expected_sequence: u64,
    pub replacement: ForkCheckpoint,
}
