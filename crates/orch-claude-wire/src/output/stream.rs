use serde_json::Value;

use crate::ClaudeWireError;
use crate::validation::{
    MAX_IDENTIFIER_BYTES, MAX_KIND_BYTES, MAX_TEXT_BYTES, ensure_string, ensure_uuid, object,
    required_string,
};

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeStreamEvent {
    session_id: String,
    delta: ClaudeStreamDelta,
    raw: Value,
}

impl ClaudeStreamEvent {
    pub(super) fn parse(raw: Value) -> Result<Self, ClaudeWireError> {
        let root = object(&raw, "payload")?;
        let session_id = required_string(
            required(root, "session_id")?,
            "session_id",
            MAX_IDENTIFIER_BYTES,
        )?;
        ensure_uuid(session_id, "session_id")?;
        let event = object(required(root, "event")?, "event")?;
        let delta = parse_delta(event)?;
        Ok(Self {
            session_id: session_id.to_owned(),
            delta,
            raw,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn delta(&self) -> &ClaudeStreamDelta {
        &self.delta
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeStreamDelta {
    Text(String),
    Thinking(String),
    Unknown(Value),
}

fn parse_delta(
    event: &serde_json::Map<String, Value>,
) -> Result<ClaudeStreamDelta, ClaudeWireError> {
    let event_type = required_string(required(event, "type")?, "event.type", MAX_KIND_BYTES)?;
    // Message-level deltas carry stop metadata, not typed content-block deltas.
    if event_type != "content_block_delta" {
        return Ok(ClaudeStreamDelta::Unknown(Value::Object(event.clone())));
    }
    let delta = required(event, "delta")?;
    let delta_object = object(delta, "event.delta")?;
    let delta_type = required_string(
        required(delta_object, "type")?,
        "event.delta.type",
        MAX_KIND_BYTES,
    )?;
    match delta_type {
        "text_delta" => parse_text(delta_object, "text").map(ClaudeStreamDelta::Text),
        "thinking_delta" => parse_text(delta_object, "thinking").map(ClaudeStreamDelta::Thinking),
        _ => Ok(ClaudeStreamDelta::Unknown(delta.clone())),
    }
}

fn parse_text(
    delta: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<String, ClaudeWireError> {
    let field = format!("event.delta.{key}");
    let text = delta
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ClaudeWireError::invalid(&field, "must be a string"))?;
    ensure_string(text, field, MAX_TEXT_BYTES)?;
    Ok(text.to_owned())
}

fn required<'a>(
    root: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a Value, ClaudeWireError> {
    root.get(field)
        .ok_or_else(|| ClaudeWireError::invalid(field, "is required"))
}
