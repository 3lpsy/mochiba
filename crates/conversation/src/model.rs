use gatehouse_wire::{ActorId, HarnessKind, ProfileId, RequestId, SessionId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentTarget {
    pub harness: HarnessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acp_agent_id: Option<String>,
    pub account_id: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TransferMode {
    Recent,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferOptions {
    pub mode: TransferMode,
    pub max_input_tokens: u32,
    pub reserve_tokens: u32,
    pub handoff_note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchRequest {
    pub target: AgentTarget,
    pub transfer: TransferOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfirmSwitch {
    pub request: SwitchRequest,
    pub preview_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationChild {
    pub session_id: SessionId,
    pub target: AgentTarget,
    pub acknowledged_cursor: u64,
    pub last_event_sequence: u64,
    pub last_message_sequence: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub profile_id: ProfileId,
    pub machine_id: String,
    pub workspace: String,
    pub active_session_id: SessionId,
    pub children: Vec<ConversationChild>,
    pub history_cursor: u64,
    #[serde(default)]
    pub history_scope: Option<SessionId>,
    pub transition: Option<SwitchTransition>,
    #[serde(default)]
    pub last_switch_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchTransition {
    pub coordinator_id: RequestId,
    pub id: RequestId,
    pub source: SessionId,
    pub destination: SessionId,
    pub phase: String,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub cursor: u64,
    pub session_id: SessionId,
    pub role: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TransferPlan {
    pub through_cursor: u64,
    pub included_entries: usize,
    pub omitted_entries: usize,
    pub estimated_input_tokens: u32,
    pub estimate_method: String,
    pub archive_path: String,
    pub context: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SwitchPreview {
    pub active_approval_policy: gatehouse_wire::ApprovalPolicy,
    pub effective_approval_policy: gatehouse_wire::ApprovalPolicy,
    pub source_event_sequence: u64,
    pub preview_id: String,
    pub conversation_id: SessionId,
    pub active_session_id: SessionId,
    pub retained_session_id: Option<SessionId>,
    pub target: AgentTarget,
    pub transfer: TransferPlan,
    pub cost_notice: String,
}

impl Conversation {
    pub fn history_id(&self) -> SessionId {
        self.history_scope.unwrap_or(self.id)
    }
}
