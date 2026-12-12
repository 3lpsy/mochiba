use serde_json::Value;

use crate::ClaudeWireError;
use crate::validation::{
    MAX_BLOCKS, MAX_IDENTIFIER_BYTES, MAX_KIND_BYTES, ensure_text, ensure_uuid, object,
    optional_string, required_string,
};

#[derive(Debug, Clone, PartialEq)]
pub struct ClaudeInit {
    session_id: String,
    claude_code_version: String,
    model: String,
    capabilities: Vec<String>,
    raw: Value,
}

impl ClaudeInit {
    pub(super) fn parse(raw: Value) -> Result<Self, ClaudeWireError> {
        let root = object(&raw, "payload")?;
        let session_id = required_string(
            required(root, "session_id")?,
            "session_id",
            MAX_IDENTIFIER_BYTES,
        )?;
        ensure_uuid(session_id, "session_id")?;
        let version = required_string(
            required(root, "claude_code_version")?,
            "claude_code_version",
            MAX_KIND_BYTES,
        )?;
        let model =
            optional_string(root.get("model"), "model", MAX_KIND_BYTES)?.unwrap_or("unknown");
        let capabilities = parse_capabilities(root.get("capabilities"))?;
        Ok(Self {
            session_id: session_id.to_owned(),
            claude_code_version: version.to_owned(),
            model: model.to_owned(),
            capabilities,
            raw,
        })
    }

    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    pub fn claude_code_version(&self) -> &str {
        &self.claude_code_version
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn capabilities(&self) -> &[String] {
        &self.capabilities
    }

    pub fn raw(&self) -> &Value {
        &self.raw
    }
}

fn required<'a>(
    root: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a Value, ClaudeWireError> {
    root.get(field)
        .ok_or_else(|| ClaudeWireError::invalid(field, "is required"))
}

fn parse_capabilities(value: Option<&Value>) -> Result<Vec<String>, ClaudeWireError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values = value
        .as_array()
        .ok_or_else(|| ClaudeWireError::invalid("capabilities", "must be an array"))?;
    if values.len() > MAX_BLOCKS {
        return Err(ClaudeWireError::invalid(
            "capabilities",
            "has too many items",
        ));
    }
    values
        .iter()
        .enumerate()
        .map(|(index, value)| {
            let field = format!("capabilities[{index}]");
            let value = value
                .as_str()
                .ok_or_else(|| ClaudeWireError::invalid(&field, "must be a string"))?;
            ensure_text(value, &field, MAX_KIND_BYTES)?;
            Ok(value.to_owned())
        })
        .collect()
}
