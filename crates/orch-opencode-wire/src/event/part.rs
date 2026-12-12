use serde_json::Value;

use super::types::{PartUpdate, ProviderPart, ProviderToolStatus};
use crate::OpenCodeWireError;
use crate::limits::{MAX_ID_BYTES, MAX_KIND_BYTES, MAX_SHORT_TEXT_BYTES, MAX_TEXT_BYTES};
use crate::validation::{
    ensure_id, object, optional_string, required_bounded_string, required_string,
};

pub(super) fn decode_update(properties: &Value) -> Result<PartUpdate, OpenCodeWireError> {
    let properties = object(properties, "properties")?;
    let session_id = required_string(
        properties,
        "sessionID",
        "properties.sessionID",
        MAX_ID_BYTES,
    )?;
    ensure_id(session_id, "properties.sessionID", "ses")?;
    let part = properties
        .get("part")
        .ok_or_else(|| OpenCodeWireError::invalid("properties.part", "is required"))?;
    let part = decode_part(part, session_id)?;
    Ok(PartUpdate {
        session_id: session_id.to_owned(),
        part,
    })
}

fn decode_part(value: &Value, outer_session_id: &str) -> Result<ProviderPart, OpenCodeWireError> {
    let part = object(value, "properties.part")?;
    let id = required_string(part, "id", "properties.part.id", MAX_ID_BYTES)?;
    let session_id = required_string(part, "sessionID", "properties.part.sessionID", MAX_ID_BYTES)?;
    let message_id = required_string(part, "messageID", "properties.part.messageID", MAX_ID_BYTES)?;
    let kind = required_string(part, "type", "properties.part.type", MAX_KIND_BYTES)?;
    ensure_id(id, "properties.part.id", "prt")?;
    ensure_id(session_id, "properties.part.sessionID", "ses")?;
    ensure_id(message_id, "properties.part.messageID", "msg")?;
    if session_id != outer_session_id {
        return Err(OpenCodeWireError::invalid(
            "properties.part.sessionID",
            "must match the event session",
        ));
    }
    Ok(match kind {
        "text" => ProviderPart::Text { id: id.to_owned() },
        "reasoning" => ProviderPart::Reasoning { id: id.to_owned() },
        "tool" => decode_tool(part, id)?,
        "step-finish" => decode_step_finish(part, id)?,
        _ => ProviderPart::Other {
            id: id.to_owned(),
            kind: kind.to_owned(),
        },
    })
}

fn decode_tool(
    part: &serde_json::Map<String, Value>,
    id: &str,
) -> Result<ProviderPart, OpenCodeWireError> {
    let call_id = required_string(part, "callID", "properties.part.callID", MAX_ID_BYTES)?;
    let name = required_string(part, "tool", "properties.part.tool", MAX_KIND_BYTES)?;
    let state = part
        .get("state")
        .ok_or_else(|| OpenCodeWireError::invalid("properties.part.state", "is required"))?;
    let state = object(state, "properties.part.state")?;
    let status = required_string(
        state,
        "status",
        "properties.part.state.status",
        MAX_KIND_BYTES,
    )?;
    let title = optional_string(
        state,
        "title",
        "properties.part.state.title",
        MAX_SHORT_TEXT_BYTES,
    )?
    .map(ToOwned::to_owned);
    let status = match status {
        "pending" => ProviderToolStatus::Pending { title },
        "running" => ProviderToolStatus::Running { title },
        "completed" => ProviderToolStatus::Completed {
            title: title.unwrap_or_else(|| name.to_owned()),
            output: required_bounded_string(
                state,
                "output",
                "properties.part.state.output",
                MAX_TEXT_BYTES,
            )?
            .to_owned(),
        },
        "error" => ProviderToolStatus::Error {
            error: required_string(
                state,
                "error",
                "properties.part.state.error",
                MAX_TEXT_BYTES,
            )?
            .to_owned(),
        },
        other => ProviderToolStatus::Other(other.to_owned()),
    };
    Ok(ProviderPart::Tool {
        id: id.to_owned(),
        call_id: call_id.to_owned(),
        name: name.to_owned(),
        status,
    })
}

fn decode_step_finish(
    part: &serde_json::Map<String, Value>,
    id: &str,
) -> Result<ProviderPart, OpenCodeWireError> {
    let tokens = part
        .get("tokens")
        .ok_or_else(|| OpenCodeWireError::invalid("properties.part.tokens", "is required"))?;
    let tokens = object(tokens, "properties.part.tokens")?;
    let input_tokens = token_count(tokens, "input")?;
    let output_tokens = token_count(tokens, "output")?;
    Ok(ProviderPart::StepFinish {
        id: id.to_owned(),
        input_tokens,
        output_tokens,
        reasoning: tokens
            .get("reasoning")
            .map(|_| token_count(tokens, "reasoning"))
            .transpose()?,
        cache_read: optional_cache(tokens, "read")?,
        cache_write: optional_cache(tokens, "write")?,
    })
}

fn token_count(
    tokens: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<u64, OpenCodeWireError> {
    tokens.get(key).and_then(Value::as_u64).ok_or_else(|| {
        OpenCodeWireError::invalid(
            format!("properties.part.tokens.{key}"),
            "must be a non-negative integer",
        )
    })
}

fn optional_cache(
    tokens: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<u64>, OpenCodeWireError> {
    let Some(cache) = tokens.get("cache") else {
        return Ok(None);
    };
    let cache = object(cache, "tokens.cache")?;
    cache.get(key).map(|_| token_count(cache, key)).transpose()
}
