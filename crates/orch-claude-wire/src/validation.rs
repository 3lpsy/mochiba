use serde_json::Value;

use crate::ClaudeWireError;

pub(crate) const MAX_IDENTIFIER_BYTES: usize = 512;
pub(crate) const MAX_KIND_BYTES: usize = 256;
pub(crate) const MAX_TEXT_BYTES: usize = 1_048_576;
pub(crate) const MAX_BLOCKS: usize = 4_096;

pub(crate) fn ensure_payload(bytes: &[u8], limit: usize) -> Result<(), ClaudeWireError> {
    if limit == 0 || bytes.len() > limit {
        return Err(ClaudeWireError::TooLarge { limit });
    }
    if bytes.is_empty() {
        return Err(ClaudeWireError::invalid("payload", "must not be empty"));
    }
    Ok(())
}

pub(crate) fn ensure_text(
    value: &str,
    field: impl Into<String>,
    limit: usize,
) -> Result<(), ClaudeWireError> {
    let field = field.into();
    if value.trim().is_empty() {
        return Err(ClaudeWireError::invalid(&field, "must not be empty"));
    }
    ensure_string(value, field, limit)
}

pub(crate) fn ensure_string(
    value: &str,
    field: impl Into<String>,
    limit: usize,
) -> Result<(), ClaudeWireError> {
    let field = field.into();
    if value.len() > limit {
        return Err(ClaudeWireError::invalid(&field, "is too large"));
    }
    if value.contains('\0') {
        return Err(ClaudeWireError::invalid(field, "must not contain NUL"));
    }
    Ok(())
}

pub(crate) fn ensure_uuid(value: &str, field: &str) -> Result<(), ClaudeWireError> {
    ensure_text(value, field, 36)?;
    let is_uuid = value.len() == 36
        && value.bytes().enumerate().all(|(index, byte)| match index {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    if !is_uuid {
        return Err(ClaudeWireError::invalid(field, "must be a UUID"));
    }
    Ok(())
}

pub fn ensure_session_id(value: &str) -> Result<(), ClaudeWireError> {
    ensure_uuid(value, "session_id")
}

pub(crate) fn required_string<'a>(
    value: &'a Value,
    field: &str,
    limit: usize,
) -> Result<&'a str, ClaudeWireError> {
    let text = value
        .as_str()
        .ok_or_else(|| ClaudeWireError::invalid(field, "must be a string"))?;
    ensure_text(text, field, limit)?;
    Ok(text)
}

pub(crate) fn optional_string<'a>(
    value: Option<&'a Value>,
    field: &str,
    limit: usize,
) -> Result<Option<&'a str>, ClaudeWireError> {
    value
        .map(|value| required_string(value, field, limit))
        .transpose()
}

pub(crate) fn object<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a serde_json::Map<String, Value>, ClaudeWireError> {
    value
        .as_object()
        .ok_or_else(|| ClaudeWireError::invalid(field, "must be an object"))
}
