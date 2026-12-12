use serde_json::Value;

use crate::WireError;

pub const MAX_JSON_LINE_BYTES: usize = 1_048_576;
pub const MAX_OPAQUE_BYTES: usize = 1_048_576;
pub const MAX_TEXT_BYTES: usize = 1_048_576;
pub(crate) const MAX_ID_BYTES: usize = 512;
pub(crate) const MAX_METHOD_BYTES: usize = 256;
pub(crate) const MAX_SHORT_TEXT_BYTES: usize = 16_384;

pub(crate) fn ensure_text(value: &str, field: &'static str, max: usize) -> Result<(), WireError> {
    if value.trim().is_empty() {
        return Err(WireError::invalid(field, "must not be empty"));
    }
    if value.len() > max || value.contains('\0') {
        return Err(WireError::invalid(
            field,
            "is too large or contains a NUL byte",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_optional_text(
    value: Option<&str>,
    field: &'static str,
    max: usize,
) -> Result<(), WireError> {
    value.map_or(Ok(()), |value| ensure_text(value, field, max))
}

pub(crate) fn ensure_json(value: &Value, field: &'static str) -> Result<(), WireError> {
    if serde_json::to_vec(value)?.len() > MAX_OPAQUE_BYTES {
        return Err(WireError::invalid(field, "encoded JSON is too large"));
    }
    Ok(())
}

pub(crate) fn required_str<'a>(value: &'a Value, key: &'static str) -> Result<&'a str, WireError> {
    let text = value
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| WireError::invalid(key, "must be a string"))?;
    ensure_text(text, key, MAX_TEXT_BYTES)?;
    Ok(text)
}

pub(crate) fn required_id<'a>(value: &'a Value, key: &'static str) -> Result<&'a str, WireError> {
    let text = required_str(value, key)?;
    ensure_text(text, key, MAX_ID_BYTES)?;
    Ok(text)
}

pub(crate) fn optional_str<'a>(
    value: &'a Value,
    key: &'static str,
    max: usize,
) -> Result<Option<&'a str>, WireError> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) => {
            ensure_text(text, key, max)?;
            Ok(Some(text))
        }
        Some(_) => Err(WireError::invalid(key, "must be a string or null")),
    }
}
