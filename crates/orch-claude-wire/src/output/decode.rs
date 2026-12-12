use serde_json::Value;

use super::{
    ClaudeControlRequest, ClaudeInit, ClaudeMessage, ClaudeOutput, ClaudeResult, ClaudeStreamEvent,
    ClaudeSystemEvent, ClaudeUnknown,
};
use crate::ClaudeWireError;
use crate::validation::{MAX_KIND_BYTES, ensure_payload, object, required_string};

impl ClaudeOutput {
    pub fn decode(line: &[u8], max_line_bytes: usize) -> Result<Self, ClaudeWireError> {
        ensure_payload(line, max_line_bytes)?;
        let raw: Value = serde_json::from_slice(line).map_err(ClaudeWireError::InvalidJson)?;
        let root = object(&raw, "payload")?;
        let message_type = required_string(
            root.get("type")
                .ok_or_else(|| ClaudeWireError::invalid("type", "is required"))?,
            "type",
            MAX_KIND_BYTES,
        )?;
        match message_type {
            "system" => decode_system(raw),
            "assistant" => ClaudeMessage::parse(raw).map(Self::Assistant),
            "user" => ClaudeMessage::parse(raw).map(Self::User),
            "stream_event" => ClaudeStreamEvent::parse(raw).map(Self::StreamEvent),
            "result" => ClaudeResult::parse(raw).map(Self::Result),
            "control_request" => ClaudeControlRequest::parse(raw).map(Self::ControlRequest),
            other => Ok(Self::Unknown(ClaudeUnknown::new(
                provider_type(other, root.get("subtype")),
                raw,
            ))),
        }
    }
}

fn decode_system(raw: Value) -> Result<ClaudeOutput, ClaudeWireError> {
    let root = object(&raw, "payload")?;
    let subtype = required_string(
        root.get("subtype")
            .ok_or_else(|| ClaudeWireError::invalid("subtype", "is required"))?,
        "subtype",
        MAX_KIND_BYTES,
    )?;
    if subtype == "init" {
        return ClaudeInit::parse(raw).map(ClaudeOutput::Init);
    }
    Ok(ClaudeOutput::System(ClaudeSystemEvent::new(
        subtype.to_owned(),
        raw,
    )))
}

fn provider_type(message_type: &str, subtype: Option<&Value>) -> String {
    subtype.and_then(Value::as_str).map_or_else(
        || message_type.to_owned(),
        |subtype| format!("{message_type}/{subtype}"),
    )
}
