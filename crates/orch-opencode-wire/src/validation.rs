use serde_json::{Map, Value};

use crate::OpenCodeWireError;

pub(crate) fn decode_json(bytes: &[u8], limit: usize) -> Result<Value, OpenCodeWireError> {
    if bytes.len() > limit {
        return Err(OpenCodeWireError::TooLarge { limit });
    }
    serde_json::from_slice(bytes).map_err(OpenCodeWireError::json)
}

pub(crate) fn object<'a>(
    value: &'a Value,
    field: &str,
) -> Result<&'a Map<String, Value>, OpenCodeWireError> {
    value
        .as_object()
        .ok_or_else(|| OpenCodeWireError::invalid(field, "must be an object"))
}

pub(crate) fn required_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    field: &str,
    max: usize,
) -> Result<&'a str, OpenCodeWireError> {
    let value = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpenCodeWireError::invalid(field, "must be a string"))?;
    ensure_text(value, field, max)?;
    Ok(value)
}

pub(crate) fn required_bounded_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    field: &str,
    max: usize,
) -> Result<&'a str, OpenCodeWireError> {
    let value = object
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpenCodeWireError::invalid(field, "must be a string"))?;
    if value.len() > max {
        return Err(OpenCodeWireError::invalid(field, "is too large"));
    }
    if value.contains('\0') {
        return Err(OpenCodeWireError::invalid(field, "must not contain NUL"));
    }
    Ok(value)
}

pub(crate) fn optional_string<'a>(
    object: &'a Map<String, Value>,
    key: &str,
    field: &str,
    max: usize,
) -> Result<Option<&'a str>, OpenCodeWireError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => {
            ensure_text(value, field, max)?;
            Ok(Some(value))
        }
        Some(_) => Err(OpenCodeWireError::invalid(field, "must be a string")),
    }
}

pub(crate) fn ensure_text(value: &str, field: &str, max: usize) -> Result<(), OpenCodeWireError> {
    if value.trim().is_empty() {
        return Err(OpenCodeWireError::invalid(field, "must not be empty"));
    }
    if value.len() > max {
        return Err(OpenCodeWireError::invalid(field, "is too large"));
    }
    if value.contains('\0') {
        return Err(OpenCodeWireError::invalid(field, "must not contain NUL"));
    }
    Ok(())
}

pub(crate) fn ensure_id(value: &str, field: &str, prefix: &str) -> Result<(), OpenCodeWireError> {
    ensure_text(value, field, crate::limits::MAX_ID_BYTES)?;
    if !value.starts_with(prefix)
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        return Err(OpenCodeWireError::invalid(
            field,
            "has an invalid identifier",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_string_array(
    value: &Value,
    field: &str,
    max_items: usize,
    max_text: usize,
) -> Result<Vec<String>, OpenCodeWireError> {
    let values = value
        .as_array()
        .ok_or_else(|| OpenCodeWireError::invalid(field, "must be an array"))?;
    if values.len() > max_items {
        return Err(OpenCodeWireError::invalid(field, "has too many items"));
    }
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let item = value.as_str().ok_or_else(|| {
                OpenCodeWireError::invalid(format!("{field}[{index}]"), "must be a string")
            })?;
            ensure_text(item, &format!("{field}[{index}]"), max_text)?;
            Ok(item.to_owned())
        })
        .collect()
}
