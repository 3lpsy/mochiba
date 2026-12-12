use super::api::{ClaudeSession, protocol_error};
use gatehouse_wire::{EnsureValid, HarnessEvent, RequestId};
use orch_claude_wire::{ClaudeInput, ClaudeOutput};
use orch_driver::DriverError;

impl ClaudeSession {
    pub(crate) async fn request_catalog(&self) -> Result<(), DriverError> {
        let request = RequestId::new().to_string();
        let input = ClaudeInput::initialize(&request).map_err(|error| protocol_error(&error))?;
        *self.catalog_request.lock().await = Some(request);
        self.write(input).await
    }

    pub(super) async fn catalog_response(&self, output: &ClaudeOutput) -> Option<HarnessEvent> {
        let ClaudeOutput::Unknown(event) = output else {
            return None;
        };
        if event.provider_type() != "control_response" {
            return None;
        }
        let response = &event.raw()["response"];
        let id = response["request_id"].as_str()?;
        let mut pending = self.catalog_request.lock().await;
        if pending.as_deref() != Some(id) {
            return None;
        }
        *pending = None;
        let models = response["response"]["models"].as_array();
        if response["subtype"] != "success" || models.is_none_or(|models| models.len() > 1000) {
            return Some(unavailable());
        }
        let mut available = Vec::new();
        let mut controls = self.controls.lock().await;
        for model in models? {
            let Some(value) = model["value"].as_str() else {
                return Some(unavailable());
            };
            if value.trim().is_empty() || value.len() > 256 || value.chars().any(char::is_control) {
                return Some(unavailable());
            }
            if !available.iter().any(|model| model == value) {
                available.push(value.to_owned());
            }
            if model["supportsEffort"] == true {
                let efforts: Vec<gatehouse_wire::Effort> = model["supportedEffortLevels"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .take(7)
                    .filter_map(|value| serde_json::from_value(value.clone()).ok())
                    .collect();
                if let Some(resolved) = model["resolvedModel"]
                    .as_str()
                    .filter(|value| value.len() <= 256)
                {
                    controls
                        .efforts
                        .insert(resolved.to_owned(), efforts.clone());
                }
                controls.efforts.insert(value.to_owned(), efforts);
            }
            if model["supportsAutoMode"] == true {
                controls.auto_models.insert(value.to_owned());
                if let Some(resolved) = model["resolvedModel"]
                    .as_str()
                    .filter(|value| value.len() <= 256)
                {
                    controls.auto_models.insert(resolved.to_owned());
                }
            }
        }
        let event = HarnessEvent::ModelsAvailable { models: available };
        Some(if event.ensure_valid().is_ok() {
            event
        } else {
            unavailable()
        })
    }
}

fn unavailable() -> HarnessEvent {
    HarnessEvent::Error {
        code: "model_catalog_unavailable".into(),
        message:
            "Claude model discovery failed; enter a model manually or retry with a new session"
                .into(),
        is_retryable: true,
    }
}

#[cfg(test)]
#[path = "catalog/tests.rs"]
mod tests;
