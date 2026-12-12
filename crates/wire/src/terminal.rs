/// Maximum concurrent terminal shells owned by one session.
pub const TERMINALS_PER_SESSION: usize = 50;

use crate::validation::ValidationBuilder;
use crate::{ActorId, EnsureValid, RequestId, SessionId, ValidationErrors};
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TerminalOperation {
    Open { columns: u16, rows: u16 },
    Input { bytes: Vec<u8> },
    Resize { columns: u16, rows: u16 },
    Close,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TerminalRequest {
    pub request_id: RequestId,
    pub terminal_id: RequestId,
    pub actor_id: ActorId,
    pub session_id: SessionId,
    pub operation: TerminalOperation,
}
impl EnsureValid for TerminalRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.merge(self.request_id.ensure_valid(), "request_id");
        v.merge(self.terminal_id.ensure_valid(), "terminal_id");
        v.merge(self.actor_id.ensure_valid(), "actor_id");
        v.merge(self.session_id.ensure_valid(), "session_id");
        match &self.operation {
            TerminalOperation::Open { columns, rows }
            | TerminalOperation::Resize { columns, rows } => v.require(
                *columns > 0 && *rows > 0 && *columns <= 500 && *rows <= 500,
                "size",
                "invalid",
                "terminal size must be within 1..500",
            ),
            TerminalOperation::Input { bytes } => v.require(
                !bytes.is_empty() && bytes.len() <= 4096,
                "bytes",
                "invalid",
                "input must contain 1..4096 bytes",
            ),
            TerminalOperation::Close => {}
        }
        v.finish()
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalEvent {
    Acknowledged {
        request_id: RequestId,
        is_success: bool,
    },
    Output {
        sequence: u64,
        bytes: Vec<u8>,
    },
    Closed,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalEnvelope {
    pub session_id: SessionId,
    pub terminal_id: RequestId,
    pub event: TerminalEvent,
}
impl EnsureValid for TerminalEnvelope {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.merge(self.session_id.ensure_valid(), "session_id");
        v.merge(self.terminal_id.ensure_valid(), "terminal_id");
        match &self.event {
            TerminalEvent::Acknowledged { request_id, .. } => {
                v.merge(request_id.ensure_valid(), "request_id");
            }
            TerminalEvent::Output { sequence, bytes } => v.require(
                *sequence > 0 && !bytes.is_empty() && bytes.len() <= 4096,
                "output",
                "invalid",
                "invalid terminal output",
            ),
            TerminalEvent::Closed => {}
        }
        v.finish()
    }
}
