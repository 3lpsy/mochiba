use crate::{CommandId, MessageAttachment, RequestId, TurnId};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageImage {
    pub image_id: RequestId,
    pub media_type: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserMessage {
    pub sequence: u64,
    pub command_id: CommandId,
    pub turn_id: TurnId,
    pub text: String,
    pub images: Vec<MessageImage>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<MessageAttachment>,
    pub submitted_at_unix_ms: u64,
    pub delivery_status: String,
    #[serde(default)]
    pub rejection_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessagePage {
    pub items: Vec<UserMessage>,
    pub next: Option<u64>,
}
