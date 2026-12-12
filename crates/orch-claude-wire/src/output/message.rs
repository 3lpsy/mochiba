use serde_json::Value;

use crate::ClaudeWireError;
use crate::validation::{
    MAX_BLOCKS, MAX_IDENTIFIER_BYTES, MAX_KIND_BYTES, MAX_TEXT_BYTES, ensure_string, ensure_uuid,
    object, required_string,
};

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeMessage {
    session_id: String,
    content: Vec<ClaudeContentBlock>,
    raw: Value,
}

impl ClaudeMessage {
    pub(super) fn parse(raw: Value) -> Result<Self, ClaudeWireError> {
        let root = object(&raw, "payload")?;
        let session_id = required_string(
            required(root, "session_id")?,
            "session_id",
            MAX_IDENTIFIER_BYTES,
        )?;
        ensure_uuid(session_id, "session_id")?;
        let message = object(required(root, "message")?, "message")?;
        let content = parse_content(required(message, "content")?)?;
        Ok(Self {
            session_id: session_id.to_owned(),
            content,
            raw,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn content(&self) -> &[ClaudeContentBlock] {
        &self.content
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeContentBlock {
    Text(String),
    Thinking(String),
    ToolUse {
        id: String,
        name: String,
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        content: Value,
        is_error: bool,
    },
    Unknown(Value),
}

fn parse_content(value: &Value) -> Result<Vec<ClaudeContentBlock>, ClaudeWireError> {
    if let Some(text) = value.as_str() {
        ensure_string(text, "message.content", MAX_TEXT_BYTES)?;
        return Ok(vec![ClaudeContentBlock::Text(text.to_owned())]);
    }
    let blocks = value
        .as_array()
        .ok_or_else(|| ClaudeWireError::invalid("message.content", "must be an array"))?;
    if blocks.len() > MAX_BLOCKS {
        return Err(ClaudeWireError::invalid(
            "message.content",
            "has too many blocks",
        ));
    }
    blocks
        .iter()
        .enumerate()
        .map(|(index, block)| parse_block(block, index))
        .collect()
}

fn parse_block(block: &Value, index: usize) -> Result<ClaudeContentBlock, ClaudeWireError> {
    let field = format!("message.content[{index}]");
    let object = object(block, &field)?;
    let block_type = required_string(
        object
            .get("type")
            .ok_or_else(|| ClaudeWireError::invalid(format!("{field}.type"), "is required"))?,
        &format!("{field}.type"),
        MAX_KIND_BYTES,
    )?;
    match block_type {
        "text" => parse_text(object, &field, "text").map(ClaudeContentBlock::Text),
        "thinking" => parse_text(object, &field, "thinking").map(ClaudeContentBlock::Thinking),
        "tool_use" => parse_tool_use(object, &field),
        "tool_result" => parse_tool_result(object, &field),
        _ => Ok(ClaudeContentBlock::Unknown(block.clone())),
    }
}

fn parse_text(
    object: &serde_json::Map<String, Value>,
    parent: &str,
    key: &str,
) -> Result<String, ClaudeWireError> {
    let field = format!("{parent}.{key}");
    let value = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| ClaudeWireError::invalid(&field, "must be a string"))?;
    ensure_string(value, field, MAX_TEXT_BYTES)?;
    Ok(value.to_owned())
}

fn parse_tool_use(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<ClaudeContentBlock, ClaudeWireError> {
    let id = required_string(
        object
            .get("id")
            .ok_or_else(|| ClaudeWireError::invalid(format!("{field}.id"), "is required"))?,
        &format!("{field}.id"),
        MAX_IDENTIFIER_BYTES,
    )?;
    let name = required_string(
        object
            .get("name")
            .ok_or_else(|| ClaudeWireError::invalid(format!("{field}.name"), "is required"))?,
        &format!("{field}.name"),
        MAX_KIND_BYTES,
    )?;
    let input = object
        .get("input")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    if !input.is_object() {
        return Err(ClaudeWireError::invalid(
            format!("{field}.input"),
            "must be an object",
        ));
    }
    Ok(ClaudeContentBlock::ToolUse {
        id: id.to_owned(),
        name: name.to_owned(),
        input,
    })
}

fn parse_tool_result(
    object: &serde_json::Map<String, Value>,
    field: &str,
) -> Result<ClaudeContentBlock, ClaudeWireError> {
    let tool_use_id = required_string(
        object.get("tool_use_id").ok_or_else(|| {
            ClaudeWireError::invalid(format!("{field}.tool_use_id"), "is required")
        })?,
        &format!("{field}.tool_use_id"),
        MAX_IDENTIFIER_BYTES,
    )?;
    let is_error = object
        .get("is_error")
        .map(Value::as_bool)
        .transpose_bool(format!("{field}.is_error"))?
        .unwrap_or(false);
    Ok(ClaudeContentBlock::ToolResult {
        tool_use_id: tool_use_id.to_owned(),
        content: object.get("content").cloned().unwrap_or(Value::Null),
        is_error,
    })
}

fn required<'a>(
    root: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a Value, ClaudeWireError> {
    root.get(field)
        .ok_or_else(|| ClaudeWireError::invalid(field, "is required"))
}

trait OptionalBool {
    fn transpose_bool(self, field: String) -> Result<Option<bool>, ClaudeWireError>;
}

impl OptionalBool for Option<Option<bool>> {
    fn transpose_bool(self, field: String) -> Result<Option<bool>, ClaudeWireError> {
        match self {
            Some(Some(value)) => Ok(Some(value)),
            Some(None) => Err(ClaudeWireError::invalid(field, "must be a boolean")),
            None => Ok(None),
        }
    }
}
