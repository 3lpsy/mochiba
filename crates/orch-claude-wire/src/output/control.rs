use serde_json::Value;

use crate::ClaudeWireError;
use crate::validation::{
    MAX_IDENTIFIER_BYTES, MAX_KIND_BYTES, object, optional_string, required_string,
};

#[derive(Debug, Clone, PartialEq)]
pub enum ClaudeControlRequest {
    Permission(ClaudePermissionRequest),
    UserDialog {
        request_id: String,
        dialog_kind: String,
        raw: Value,
    },
    Unknown {
        request_id: String,
        subtype: String,
        raw: Value,
    },
}

impl ClaudeControlRequest {
    pub(super) fn parse(raw: Value) -> Result<Self, ClaudeWireError> {
        let root = object(&raw, "payload")?;
        let request_id = required_string(
            required(root, "request_id")?,
            "request_id",
            MAX_IDENTIFIER_BYTES,
        )?
        .to_owned();
        let request = object(required(root, "request")?, "request")?.clone();
        let subtype = required_string(
            required(&request, "subtype")?,
            "request.subtype",
            MAX_KIND_BYTES,
        )?
        .to_owned();
        match subtype.as_str() {
            "can_use_tool" => {
                ClaudePermissionRequest::parse(&request_id, &request, raw).map(Self::Permission)
            }
            "request_user_dialog" => {
                let dialog_kind = required_string(
                    required(&request, "dialog_kind")?,
                    "request.dialog_kind",
                    MAX_KIND_BYTES,
                )?;
                Ok(Self::UserDialog {
                    request_id,
                    dialog_kind: dialog_kind.to_owned(),
                    raw,
                })
            }
            _ => Ok(Self::Unknown {
                request_id,
                subtype,
                raw,
            }),
        }
    }

    pub fn request_id(&self) -> &str {
        match self {
            Self::Permission(request) => request.request_id(),
            Self::UserDialog { request_id, .. } | Self::Unknown { request_id, .. } => request_id,
        }
    }

    pub fn raw(&self) -> &Value {
        match self {
            Self::Permission(request) => request.raw(),
            Self::UserDialog { raw, .. } | Self::Unknown { raw, .. } => raw,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudePermissionRequest {
    request_id: String,
    tool_name: String,
    tool_use_id: String,
    input: Value,
    title: Option<String>,
    display_name: Option<String>,
    description: Option<String>,
    is_user_interaction_required: bool,
    raw: Value,
}

impl ClaudePermissionRequest {
    fn parse(
        request_id: &str,
        request: &serde_json::Map<String, Value>,
        raw: Value,
    ) -> Result<Self, ClaudeWireError> {
        let tool_name = required_string(
            required(request, "tool_name")?,
            "request.tool_name",
            MAX_KIND_BYTES,
        )?;
        let tool_use_id = required_string(
            required(request, "tool_use_id")?,
            "request.tool_use_id",
            MAX_IDENTIFIER_BYTES,
        )?;
        let input = required(request, "input")?.clone();
        if !input.is_object() {
            return Err(ClaudeWireError::invalid(
                "request.input",
                "must be an object",
            ));
        }
        let is_user_interaction_required = optional_bool(
            request.get("requires_user_interaction"),
            "request.requires_user_interaction",
        )?
        .unwrap_or(false);
        Ok(Self {
            request_id: request_id.to_owned(),
            tool_name: tool_name.to_owned(),
            tool_use_id: tool_use_id.to_owned(),
            input,
            title: optional_owned(request, "title", 16_384)?,
            display_name: optional_owned(request, "display_name", MAX_KIND_BYTES)?,
            description: optional_owned(request, "description", 16_384)?,
            is_user_interaction_required,
            raw,
        })
    }

    pub fn request_id(&self) -> &str {
        &self.request_id
    }

    pub fn tool_name(&self) -> &str {
        &self.tool_name
    }

    pub fn tool_use_id(&self) -> &str {
        &self.tool_use_id
    }

    pub fn input(&self) -> &Value {
        &self.input
    }

    pub fn title(&self) -> Option<&str> {
        self.title.as_deref()
    }

    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }

    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }

    pub fn is_user_interaction_required(&self) -> bool {
        self.is_user_interaction_required
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

fn optional_owned(
    object: &serde_json::Map<String, Value>,
    key: &str,
    limit: usize,
) -> Result<Option<String>, ClaudeWireError> {
    optional_string(object.get(key), &format!("request.{key}"), limit)
        .map(|value| value.map(ToOwned::to_owned))
}

fn optional_bool(value: Option<&Value>, field: &str) -> Result<Option<bool>, ClaudeWireError> {
    value
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| ClaudeWireError::invalid(field, "must be a boolean"))
        })
        .transpose()
}

fn required<'a>(
    root: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a Value, ClaudeWireError> {
    root.get(field)
        .ok_or_else(|| ClaudeWireError::invalid(field, "is required"))
}
