use crate::{CommandId, SessionId, TurnId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowupRequest {
    pub id: CommandId,
    pub text: String,
    #[serde(default)]
    pub due_at: u64,
    #[serde(default)]
    pub repeat_seconds: Option<u32>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedFollowup {
    pub delivery: FollowupDelivery,
    pub request: FollowupRequest,
    pub session: SessionId,
    pub next_at: u64,
    pub command_id: CommandId,
    pub turn_id: TurnId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FollowupDelivery {
    Queued,
    Dispatched { target: SessionId, sent_at: u64 },
    Rejected,
}
