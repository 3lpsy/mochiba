use serde::Serialize;

use crate::OpenCodeWireError;
use crate::limits::{MAX_KIND_BYTES, MAX_TEXT_BYTES};
use crate::validation::ensure_text;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelRef {
    #[serde(rename = "providerID")]
    pub provider_id: String,
    #[serde(rename = "modelID")]
    pub model_id: String,
}

impl ModelRef {
    pub fn parse(value: &str) -> Result<Self, OpenCodeWireError> {
        let (provider_id, model_id) = value
            .split_once('/')
            .ok_or_else(|| OpenCodeWireError::invalid("model", "must use provider/model"))?;
        let model = Self {
            provider_id: provider_id.to_owned(),
            model_id: model_id.to_owned(),
        };
        model.ensure_valid()?;
        Ok(model)
    }

    pub fn ensure_valid(&self) -> Result<(), OpenCodeWireError> {
        ensure_text(&self.provider_id, "model.providerID", MAX_KIND_BYTES)?;
        ensure_text(&self.model_id, "model.modelID", MAX_KIND_BYTES)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PromptPart {
    Text { text: String },
    File { mime: String, url: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptRequest {
    pub parts: Vec<PromptPart>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<PromptAgent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub variant: Option<gatehouse_wire::Effort>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PromptAgent {
    Plan,
}

impl PromptRequest {
    pub fn text(
        text: impl Into<String>,
        model: Option<ModelRef>,
    ) -> Result<Self, OpenCodeWireError> {
        let request = Self {
            parts: vec![PromptPart::Text { text: text.into() }],
            model,
            variant: None,
            agent: None,
        };
        request.ensure_valid()?;
        Ok(request)
    }

    pub fn ensure_valid(&self) -> Result<(), OpenCodeWireError> {
        if self.parts.is_empty() || self.parts.len() > gatehouse_wire::MAX_ATTACHMENTS + 1 {
            return Err(OpenCodeWireError::invalid(
                "parts",
                "expected a message with at most four attached files",
            ));
        }
        for part in &self.parts {
            match part {
                PromptPart::Text { text } => ensure_text(text, "parts.text", MAX_TEXT_BYTES)?,
                PromptPart::File { mime, url } => {
                    let prefix = format!("data:{mime};base64,");
                    let data = url.strip_prefix(&prefix).ok_or_else(|| {
                        OpenCodeWireError::invalid("url", "inline image required")
                    })?;
                    let image = gatehouse_wire::ImageAttachment {
                        image_id: gatehouse_wire::RequestId::new(),
                        media_type: mime.clone(),
                        data_base64: data.into(),
                    };
                    gatehouse_wire::EnsureValid::ensure_valid(&image)
                        .map_err(|_| OpenCodeWireError::invalid("image", "invalid inline image"))?;
                }
            }
        }
        if let Some(model) = &self.model {
            model.ensure_valid()?;
        }
        Ok(())
    }
}
