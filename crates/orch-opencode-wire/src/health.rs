use serde::{Deserialize, Serialize};

use crate::OpenCodeWireError;
use crate::limits::{MAX_HTTP_BODY_BYTES, MAX_KIND_BYTES};
use crate::validation::{decode_json, ensure_text};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HealthResponse {
    pub healthy: bool,
    pub version: String,
}

impl HealthResponse {
    pub fn decode(bytes: &[u8]) -> Result<Self, OpenCodeWireError> {
        let value = decode_json(bytes, MAX_HTTP_BODY_BYTES)?;
        let health: Self = serde_json::from_value(value).map_err(OpenCodeWireError::json)?;
        health.ensure_valid()?;
        Ok(health)
    }

    pub fn ensure_valid(&self) -> Result<(), OpenCodeWireError> {
        if !self.healthy {
            return Err(OpenCodeWireError::invalid("healthy", "must be true"));
        }
        ensure_text(&self.version, "version", MAX_KIND_BYTES)
    }
}
