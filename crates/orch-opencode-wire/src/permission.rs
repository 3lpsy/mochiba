use serde::Serialize;
use serde_json::Value;

use crate::OpenCodeWireError;
use crate::limits::{MAX_ITEMS, MAX_KIND_BYTES, MAX_SHORT_TEXT_BYTES};
use crate::validation::{ensure_id, ensure_string_array, ensure_text, object, required_string};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PermissionResponse {
    Once,
    Always,
    Reject,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PermissionReply {
    pub reply: PermissionResponse,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PermissionRequest {
    pub id: String,
    pub session_id: String,
    pub summary: String,
    pub details: Value,
}

impl PermissionRequest {
    pub(crate) fn decode(properties: &Value) -> Result<Self, OpenCodeWireError> {
        let object = object(properties, "properties")?;
        let id = required_string(object, "id", "properties.id", 512)?.to_owned();
        let session_id =
            required_string(object, "sessionID", "properties.sessionID", 512)?.to_owned();
        ensure_id(&id, "properties.id", "per")?;
        ensure_id(&session_id, "properties.sessionID", "ses")?;
        let action = object
            .get("action")
            .or_else(|| object.get("permission"))
            .and_then(Value::as_str)
            .ok_or_else(|| OpenCodeWireError::invalid("properties.action", "must be a string"))?;
        ensure_text(action, "properties.action", MAX_KIND_BYTES)?;
        let resources = object
            .get("resources")
            .or_else(|| object.get("patterns"))
            .map(|value| ensure_string_array(value, "properties.resources", MAX_ITEMS, 4_096))
            .transpose()?
            .unwrap_or_default();
        let suffix = if resources.is_empty() {
            String::new()
        } else {
            format!(": {}", resources.join(", "))
        };
        let summary = format!("{action}{suffix}");
        ensure_text(&summary, "permission.summary", MAX_SHORT_TEXT_BYTES)?;
        Ok(Self {
            id,
            session_id,
            summary,
            details: properties.clone(),
        })
    }
}
