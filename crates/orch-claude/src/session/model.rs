use super::api::{ClaudeSession, protocol_error};
use gatehouse_wire::{HarnessEvent, RequestId};
use orch_claude_wire::{ClaudeInput, ClaudeOutput};
use orch_driver::DriverError;

impl ClaudeSession {
    pub(super) async fn select_model(&self, model: String) -> Result<(), DriverError> {
        if !self.controls.lock().await.is_model_allowed(&model) {
            return Err(DriverError::context(
                "model",
                "Reset effort or change permissions before choosing this model",
            ));
        }
        let request = RequestId::new().to_string();
        let mut pending = self.models.lock().await;
        if !pending.is_empty() {
            return Err(DriverError::context(
                "model",
                "another model change is pending",
            ));
        }
        let input =
            ClaudeInput::set_model(&request, &model).map_err(|error| protocol_error(&error))?;
        pending.insert(request.clone(), model);
        if let Err(error) = self.write(input).await {
            pending.remove(&request);
            return Err(error);
        }
        Ok(())
    }
    pub(super) async fn model_response(&self, output: &ClaudeOutput) -> Option<HarnessEvent> {
        let ClaudeOutput::Unknown(event) = output else {
            return None;
        };
        if event.provider_type() != "control_response" {
            return None;
        }
        let response = &event.raw()["response"];
        let id = response["request_id"].as_str()?;
        let model = self.models.lock().await.remove(id)?;
        Some(if response["subtype"] == "success" {
            self.controls.lock().await.model = Some(model.clone());
            HarnessEvent::ModelChanged { model }
        } else {
            HarnessEvent::Error {
                code: "model_rejected".into(),
                message: "Provider rejected the model change".into(),
                is_retryable: false,
            }
        })
    }
}

#[cfg(test)]
#[path = "model/tests.rs"]
mod tests;
