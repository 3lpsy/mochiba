use serde_json::Value;

use super::{ClaudeControlRequest, ClaudeInit, ClaudeMessage, ClaudeResult, ClaudeStreamEvent};

#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeOutput {
    Init(ClaudeInit),
    Assistant(ClaudeMessage),
    User(ClaudeMessage),
    StreamEvent(ClaudeStreamEvent),
    Result(ClaudeResult),
    ControlRequest(ClaudeControlRequest),
    System(ClaudeSystemEvent),
    Unknown(ClaudeUnknown),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeSystemEvent {
    subtype: String,
    raw: Value,
}

impl ClaudeSystemEvent {
    pub(super) fn new(subtype: String, raw: Value) -> Self {
        Self { subtype, raw }
    }

    pub fn subtype(&self) -> &str {
        &self.subtype
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeUnknown {
    provider_type: String,
    raw: Value,
}

impl ClaudeUnknown {
    pub(super) fn new(provider_type: String, raw: Value) -> Self {
        Self { provider_type, raw }
    }

    pub fn provider_type(&self) -> &str {
        &self.provider_type
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}
