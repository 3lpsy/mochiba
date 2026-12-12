use serde::Serialize;
use serde_json::{Value, json};

use crate::ClaudeWireError;
use crate::validation::{MAX_IDENTIFIER_BYTES, MAX_TEXT_BYTES, ensure_payload, ensure_text};

#[derive(Debug, Clone, Serialize)]
#[serde(transparent)]
pub struct ClaudeInput(Value);

impl ClaudeInput {
    pub fn user_message(turn_id: &str, text: &str) -> Result<Self, ClaudeWireError> {
        crate::validation::ensure_uuid(turn_id, "uuid")?;
        ensure_text(text, "message.content.text", MAX_TEXT_BYTES)?;
        Ok(Self(json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": [{"type": "text", "text": text}],
            },
            "parent_tool_use_id": null,
            "uuid": turn_id,
        })))
    }

    pub fn rich_message(
        turn_id: &str,
        text: &str,
        images: &[gatehouse_wire::ImageAttachment],
    ) -> Result<Self, ClaudeWireError> {
        use gatehouse_wire::EnsureValid as _;
        let command = gatehouse_wire::HarnessCommand::SendRichMessage {
            turn_id: turn_id
                .parse()
                .map_err(|_| ClaudeWireError::invalid("uuid", "invalid turn"))?,
            text: text.into(),
            images: images.to_vec(),
        };
        command
            .ensure_valid()
            .map_err(|_| ClaudeWireError::invalid("images", "invalid content"))?;
        let mut content = Vec::new();
        if !text.is_empty() {
            content.push(json!({"type":"text", "text":text}));
        }
        for image in images {
            content.push(json!({"type":"image", "source":{"type":"base64", "media_type":image.media_type, "data":image.data_base64}}));
        }
        Ok(Self(
            json!({"type":"user", "message":{"role":"user", "content":content}, "parent_tool_use_id":null, "uuid":turn_id}),
        ))
    }

    pub fn initialize(request_id: &str) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        Ok(control_request(
            request_id,
            &json!({"subtype":"initialize"}),
        ))
    }

    pub fn set_model(request_id: &str, model: &str) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        ensure_text(model, "model", 256)?;
        Ok(control_request(
            request_id,
            &json!({"subtype":"set_model", "model":model}),
        ))
    }

    pub fn set_effort(
        request_id: &str,
        effort: Option<gatehouse_wire::Effort>,
    ) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        Ok(control_request(
            request_id,
            &json!({"subtype":"apply_flag_settings", "settings":{"effortLevel":effort}}),
        ))
    }

    pub fn set_permission_mode(request_id: &str, mode: &str) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        if !matches!(
            mode,
            "default" | "plan" | "dontAsk" | "auto" | "bypassPermissions"
        ) {
            return Err(ClaudeWireError::invalid(
                "mode",
                "unsupported permission mode",
            ));
        }
        Ok(control_request(
            request_id,
            &json!({"subtype":"set_permission_mode", "mode":mode}),
        ))
    }

    pub fn interrupt(request_id: &str, is_queued_cancelled: bool) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        let mut request = json!({"subtype": "interrupt"});
        if is_queued_cancelled {
            request["cancel_queued"] = Value::Bool(true);
        }
        Ok(control_request(request_id, &request))
    }

    pub fn allow_permission(
        request_id: &str,
        tool_use_id: &str,
        updated_input: &Value,
    ) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        ensure_text(tool_use_id, "response.toolUseID", MAX_IDENTIFIER_BYTES)?;
        if !updated_input.is_object() {
            return Err(ClaudeWireError::invalid(
                "response.updatedInput",
                "must be an object",
            ));
        }
        Ok(control_response(
            request_id,
            &json!({
                "behavior": "allow",
                "updatedInput": updated_input,
                "toolUseID": tool_use_id,
            }),
        ))
    }

    pub fn deny_permission(
        request_id: &str,
        tool_use_id: &str,
        message: &str,
    ) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        ensure_text(tool_use_id, "response.toolUseID", MAX_IDENTIFIER_BYTES)?;
        ensure_text(message, "response.message", 16_384)?;
        Ok(control_response(
            request_id,
            &json!({
                "behavior": "deny",
                "message": message,
                "toolUseID": tool_use_id,
            }),
        ))
    }

    pub fn cancel_dialog(request_id: &str) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        Ok(control_response(
            request_id,
            &json!({"behavior": "cancelled"}),
        ))
    }

    pub fn reject_control(request_id: &str) -> Result<Self, ClaudeWireError> {
        ensure_request_id(request_id)?;
        Ok(Self(json!({
            "type": "control_response",
            "response": {
                "subtype": "error",
                "request_id": request_id,
                "error": "unsupported control request",
            },
        })))
    }

    pub fn encode(&self, max_line_bytes: usize) -> Result<Vec<u8>, ClaudeWireError> {
        let mut bytes = serde_json::to_vec(&self.0).map_err(ClaudeWireError::InvalidJson)?;
        ensure_payload(&bytes, max_line_bytes)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    pub fn as_value(&self) -> &Value {
        &self.0
    }
}

fn ensure_request_id(request_id: &str) -> Result<(), ClaudeWireError> {
    ensure_text(request_id, "request_id", MAX_IDENTIFIER_BYTES)
}

fn control_request(request_id: &str, request: &Value) -> ClaudeInput {
    ClaudeInput(json!({
        "type": "control_request",
        "request_id": request_id,
        "request": request,
    }))
}

fn control_response(request_id: &str, response: &Value) -> ClaudeInput {
    ClaudeInput(json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": response,
        },
    }))
}
