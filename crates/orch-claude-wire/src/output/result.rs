use serde_json::Value;

use crate::ClaudeWireError;
use crate::validation::{
    MAX_BLOCKS, MAX_IDENTIFIER_BYTES, MAX_KIND_BYTES, MAX_TEXT_BYTES, ensure_string, ensure_uuid,
    object, optional_string, required_string,
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClaudeUsage {
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub measured_input: Option<u64>,
    pub measured_output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeResult {
    session_id: String,
    subtype: String,
    is_error: bool,
    result: Option<String>,
    errors: Vec<String>,
    user_message_uuid: Option<String>,
    usage: ClaudeUsage,
    raw: Value,
}

impl ClaudeResult {
    pub(super) fn parse(raw: Value) -> Result<Self, ClaudeWireError> {
        let root = object(&raw, "payload")?;
        let session_id = required_string(
            required(root, "session_id")?,
            "session_id",
            MAX_IDENTIFIER_BYTES,
        )?;
        ensure_uuid(session_id, "session_id")?;
        let subtype = required_string(required(root, "subtype")?, "subtype", MAX_KIND_BYTES)?;
        let is_error = required(root, "is_error")?
            .as_bool()
            .ok_or_else(|| ClaudeWireError::invalid("is_error", "must be a boolean"))?;
        let result = parse_result(root.get("result"))?;
        let errors = parse_errors(root.get("errors"))?;
        let user_message_uuid = optional_string(
            root.get("user_message_uuid"),
            "user_message_uuid",
            MAX_IDENTIFIER_BYTES,
        )?
        .map(ToOwned::to_owned);
        if let Some(uuid) = &user_message_uuid {
            ensure_uuid(uuid, "user_message_uuid")?;
        }
        let usage = parse_usage(root.get("usage"))?;
        Ok(Self {
            session_id: session_id.to_owned(),
            subtype: subtype.to_owned(),
            is_error,
            result,
            errors,
            user_message_uuid,
            usage,
            raw,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn subtype(&self) -> &str {
        &self.subtype
    }

    pub fn is_error(&self) -> bool {
        self.is_error
    }

    pub fn result(&self) -> Option<&str> {
        self.result.as_deref()
    }

    pub fn errors(&self) -> &[String] {
        &self.errors
    }

    pub fn user_message_uuid(&self) -> Option<&str> {
        self.user_message_uuid.as_deref()
    }

    pub fn usage(&self) -> ClaudeUsage {
        self.usage
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

fn parse_result(value: Option<&Value>) -> Result<Option<String>, ClaudeWireError> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let text = value
        .as_str()
        .ok_or_else(|| ClaudeWireError::invalid("result", "must be a string"))?;
    ensure_string(text, "result", MAX_TEXT_BYTES)?;
    Ok(Some(text.to_owned()))
}

fn parse_errors(value: Option<&Value>) -> Result<Vec<String>, ClaudeWireError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let errors = value
        .as_array()
        .ok_or_else(|| ClaudeWireError::invalid("errors", "must be an array"))?;
    if errors.len() > MAX_BLOCKS {
        return Err(ClaudeWireError::invalid("errors", "has too many items"));
    }
    errors
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let field = format!("errors[{index}]");
            let text = value
                .as_str()
                .ok_or_else(|| ClaudeWireError::invalid(&field, "must be a string"))?;
            ensure_string(text, field, 16_384)?;
            Ok(text.to_owned())
        })
        .collect()
}

fn parse_usage(value: Option<&Value>) -> Result<ClaudeUsage, ClaudeWireError> {
    let Some(value) = value else {
        return Ok(ClaudeUsage::default());
    };
    let usage = object(value, "usage")?;
    Ok(ClaudeUsage {
        measured_input: optional_u64(usage.get("input_tokens"), "usage.input_tokens")?,
        measured_output: optional_u64(usage.get("output_tokens"), "usage.output_tokens")?,
        cache_read: optional_u64(
            usage.get("cache_read_input_tokens"),
            "usage.cache_read_input_tokens",
        )?,
        cache_write: optional_u64(
            usage.get("cache_creation_input_tokens"),
            "usage.cache_creation_input_tokens",
        )?,
        input_tokens: optional_u64(usage.get("input_tokens"), "usage.input_tokens")?.unwrap_or(0),
        output_tokens: optional_u64(usage.get("output_tokens"), "usage.output_tokens")?
            .unwrap_or(0),
    })
}

fn optional_u64(value: Option<&Value>, field: &str) -> Result<Option<u64>, ClaudeWireError> {
    value
        .map(|value| {
            value
                .as_u64()
                .ok_or_else(|| ClaudeWireError::invalid(field, "must be an unsigned integer"))
        })
        .transpose()
}

fn required<'a>(
    root: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a Value, ClaudeWireError> {
    root.get(field)
        .ok_or_else(|| ClaudeWireError::invalid(field, "is required"))
}
