use std::collections::BTreeMap;

use serde_json::Value;

use crate::limits::{MAX_HTTP_BODY_BYTES, MAX_KIND_BYTES, MAX_SHORT_TEXT_BYTES};
use crate::validation::{decode_json, ensure_id, object, required_string};
use crate::{OpenCodeWireError, ProviderStatus};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionStatusSnapshot(BTreeMap<String, ProviderStatus>);

impl SessionStatusSnapshot {
    pub fn decode(bytes: &[u8]) -> Result<Self, OpenCodeWireError> {
        let value = decode_json(bytes, MAX_HTTP_BODY_BYTES)?;
        let values = object(&value, "statuses")?;
        if values.len() > 1_024 {
            return Err(OpenCodeWireError::invalid(
                "statuses",
                "has too many sessions",
            ));
        }
        let mut statuses = BTreeMap::new();
        for (session_id, status) in values {
            ensure_id(session_id, "statuses.sessionID", "ses")?;
            statuses.insert(session_id.clone(), decode_status(status)?);
        }
        Ok(Self(statuses))
    }

    pub fn get(&self, session_id: &str) -> Option<&ProviderStatus> {
        self.0.get(session_id)
    }
}

fn decode_status(value: &Value) -> Result<ProviderStatus, OpenCodeWireError> {
    let status = object(value, "status")?;
    let kind = required_string(status, "type", "status.type", MAX_KIND_BYTES)?;
    Ok(match kind {
        "idle" => ProviderStatus::Idle,
        "busy" => ProviderStatus::Busy,
        "retry" => ProviderStatus::Retry {
            message: required_string(status, "message", "status.message", MAX_SHORT_TEXT_BYTES)?
                .to_owned(),
        },
        other => ProviderStatus::Other(other.to_owned()),
    })
}
