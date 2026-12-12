use serde_json::Value;

use super::request::{decode_question, decode_session_error};
use super::types::{
    EventData, OpenCodeEvent, PartDelta, ProviderStatus, SessionMarker, StatusUpdate,
};
use crate::limits::{MAX_ID_BYTES, MAX_KIND_BYTES, MAX_SSE_EVENT_BYTES, MAX_TEXT_BYTES};
use crate::validation::{
    decode_json, ensure_id, object, optional_string, required_bounded_string, required_string,
};
use crate::{OpenCodeWireError, PermissionRequest};

impl OpenCodeEvent {
    pub fn decode(bytes: &[u8]) -> Result<Self, OpenCodeWireError> {
        let raw = decode_json(bytes, MAX_SSE_EVENT_BYTES)?;
        let root = object(&raw, "event")?;
        let payload = root.get("payload").unwrap_or(&raw);
        let payload_object = object(payload, "event.payload")?;
        let id =
            optional_string(payload_object, "id", "event.id", MAX_ID_BYTES)?.map(ToOwned::to_owned);
        if let Some(id) = &id {
            ensure_id(id, "event.id", "evt")?;
        }
        let event_type =
            required_string(payload_object, "type", "event.type", MAX_KIND_BYTES)?.to_owned();
        let properties = payload_object
            .get("properties")
            .ok_or_else(|| OpenCodeWireError::invalid("event.properties", "is required"))?;
        object(properties, "event.properties")?;
        let data = decode_data(&event_type, properties)?;
        Ok(Self {
            id,
            event_type,
            data,
            raw,
        })
    }
}

fn decode_data(event_type: &str, properties: &Value) -> Result<EventData, OpenCodeWireError> {
    Ok(match event_type {
        "message.part.delta" => EventData::PartDelta(decode_delta(properties)?),
        "message.part.updated" => EventData::PartUpdated(super::part::decode_update(properties)?),
        "session.status" => EventData::Status(decode_status(properties)?),
        "session.idle" => EventData::Idle(decode_marker(properties)?),
        "session.error" => EventData::Error(decode_session_error(properties)?),
        "permission.asked" | "permission.v2.asked" => {
            EventData::Permission(PermissionRequest::decode(properties)?)
        }
        "question.asked" | "question.v2.asked" => EventData::Question(decode_question(properties)?),
        _ => EventData::Other,
    })
}

fn decode_delta(properties: &Value) -> Result<PartDelta, OpenCodeWireError> {
    let object = object(properties, "properties")?;
    let session_id = required_string(object, "sessionID", "properties.sessionID", MAX_ID_BYTES)?;
    let message_id = required_string(object, "messageID", "properties.messageID", MAX_ID_BYTES)?;
    let part_id = required_string(object, "partID", "properties.partID", MAX_ID_BYTES)?;
    let field = required_string(object, "field", "properties.field", MAX_KIND_BYTES)?;
    let delta = required_bounded_string(object, "delta", "properties.delta", MAX_TEXT_BYTES)?;
    ensure_id(session_id, "properties.sessionID", "ses")?;
    ensure_id(message_id, "properties.messageID", "msg")?;
    ensure_id(part_id, "properties.partID", "prt")?;
    Ok(PartDelta {
        session_id: session_id.to_owned(),
        message_id: message_id.to_owned(),
        part_id: part_id.to_owned(),
        field: field.to_owned(),
        delta: delta.to_owned(),
    })
}

fn decode_status(properties: &Value) -> Result<StatusUpdate, OpenCodeWireError> {
    let properties = object(properties, "properties")?;
    let session_id = required_string(
        properties,
        "sessionID",
        "properties.sessionID",
        MAX_ID_BYTES,
    )?;
    ensure_id(session_id, "properties.sessionID", "ses")?;
    let status = properties
        .get("status")
        .ok_or_else(|| OpenCodeWireError::invalid("properties.status", "is required"))?;
    let status = object(status, "properties.status")?;
    let kind = required_string(status, "type", "properties.status.type", MAX_KIND_BYTES)?;
    let status = match kind {
        "idle" => ProviderStatus::Idle,
        "busy" => ProviderStatus::Busy,
        "retry" => ProviderStatus::Retry {
            message: required_string(status, "message", "properties.status.message", 16_384)?
                .to_owned(),
        },
        other => ProviderStatus::Other(other.to_owned()),
    };
    Ok(StatusUpdate {
        session_id: session_id.to_owned(),
        status,
    })
}

fn decode_marker(properties: &Value) -> Result<SessionMarker, OpenCodeWireError> {
    let object = object(properties, "properties")?;
    let session_id = required_string(object, "sessionID", "properties.sessionID", MAX_ID_BYTES)?;
    ensure_id(session_id, "properties.sessionID", "ses")?;
    Ok(SessionMarker {
        session_id: session_id.to_owned(),
    })
}
