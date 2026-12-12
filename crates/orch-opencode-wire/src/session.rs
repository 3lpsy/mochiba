use serde::{Deserialize, Serialize};

use crate::limits::{MAX_HTTP_BODY_BYTES, MAX_SHORT_TEXT_BYTES};
use crate::validation::{decode_json, ensure_id, ensure_text};
use crate::{ModelRef, OpenCodeWireError};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSessionRequest {
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<CreateModelRef>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreateModelRef {
    #[serde(rename = "id")]
    pub id: String,
    #[serde(rename = "providerID")]
    pub provider_id: String,
}

impl CreateSessionRequest {
    pub fn new(
        title: impl Into<String>,
        model: Option<&ModelRef>,
    ) -> Result<Self, OpenCodeWireError> {
        let request = Self {
            title: title.into(),
            model: model.map(|model| CreateModelRef {
                id: model.model_id.clone(),
                provider_id: model.provider_id.clone(),
            }),
        };
        request.ensure_valid()?;
        Ok(request)
    }

    pub fn ensure_valid(&self) -> Result<(), OpenCodeWireError> {
        ensure_text(&self.title, "title", MAX_SHORT_TEXT_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSession {
    pub id: String,
    pub directory: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub version: Option<String>,
}

impl ProviderSession {
    pub fn ensure_id(value: &str) -> Result<(), OpenCodeWireError> {
        ensure_id(value, "provider_session_id", "ses")
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, OpenCodeWireError> {
        let value = decode_json(bytes, MAX_HTTP_BODY_BYTES)?;
        let session: Self = serde_json::from_value(value).map_err(OpenCodeWireError::json)?;
        session.ensure_valid()?;
        Ok(session)
    }

    pub fn ensure_valid(&self) -> Result<(), OpenCodeWireError> {
        Self::ensure_id(&self.id)?;
        ensure_text(&self.directory, "directory", 4_096)?;
        if !std::path::Path::new(&self.directory).is_absolute() {
            return Err(OpenCodeWireError::invalid(
                "directory",
                "must be an absolute path",
            ));
        }
        if let Some(title) = &self.title {
            ensure_text(title, "title", MAX_SHORT_TEXT_BYTES)?;
        }
        if let Some(version) = &self.version {
            ensure_text(version, "version", 256)?;
        }
        Ok(())
    }
}
