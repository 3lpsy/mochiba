use crate::{ActorId, EnsureValid, RequestId, SessionId, ValidationErrors};
use serde::{Deserialize, Serialize};

/// Ephemeral ordered byte streams. These messages are never persisted or replayed.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditorRequest {
    pub stream_id: RequestId,
    pub session_id: SessionId,
    pub actor_id: ActorId,
    pub operation: EditorOperation,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum EditorOperation {
    Open,
    Data { bytes: Vec<u8> },
    Close,
    Shutdown,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EditorEvent {
    pub stream_id: RequestId,
    pub session_id: SessionId,
    pub operation: EditorOperation,
}
impl EnsureValid for EditorRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        self.actor_id.ensure_valid()?;
        self.session_id.ensure_valid()?;
        self.stream_id.ensure_valid()?;
        self.operation.ensure_valid()
    }
}
impl EnsureValid for EditorEvent {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        self.session_id.ensure_valid()?;
        self.stream_id.ensure_valid()?;
        self.operation.ensure_valid()
    }
}
impl EnsureValid for EditorOperation {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = crate::validation::ValidationBuilder::default();
        if let Self::Data { bytes } = self {
            validation.require(
                !bytes.is_empty() && bytes.len() <= 65536,
                "bytes",
                "invalid_size",
                "editor chunks must contain 1 to 65536 bytes",
            );
        }
        validation.finish()
    }
}
