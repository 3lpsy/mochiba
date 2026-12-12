use serde_json::Value;

use crate::OpenCodeWireError;
use crate::limits::MAX_SCHEMA_BODY_BYTES;
use crate::validation::{decode_json, object, required_string};

#[derive(Debug, Clone, PartialEq)]
pub struct OpenApiDocument(Value);

impl OpenApiDocument {
    pub fn is_permission_update_supported(&self) -> bool {
        let schema = &self.0["paths"]["/session/{sessionID}"]["patch"]["requestBody"]["content"]["application/json"]
            ["schema"];
        let schema = schema
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|reference| reference.strip_prefix('#'))
            .and_then(|reference| self.0.pointer(reference))
            .unwrap_or(schema);
        schema["properties"]["permission"].is_object()
    }
    pub fn decode(bytes: &[u8]) -> Result<Self, OpenCodeWireError> {
        let value = decode_json(bytes, MAX_SCHEMA_BODY_BYTES)?;
        let document = Self(value);
        document.ensure_supported()?;
        Ok(document)
    }

    pub fn ensure_supported(&self) -> Result<(), OpenCodeWireError> {
        let root = object(&self.0, "document")?;
        let version = required_string(root, "openapi", "openapi", 32)?;
        if !version.starts_with("3.") {
            return Err(OpenCodeWireError::invalid(
                "openapi",
                "must describe OpenAPI 3",
            ));
        }
        let paths = root
            .get("paths")
            .ok_or_else(|| OpenCodeWireError::invalid("paths", "is required"))?;
        let paths = object(paths, "paths")?;
        for (path, method) in [
            ("/global/health", "get"),
            ("/event", "get"),
            ("/session", "post"),
            ("/session/{sessionID}", "get"),
            ("/session/status", "get"),
            ("/session/{sessionID}/prompt_async", "post"),
            ("/session/{sessionID}/abort", "post"),
            ("/permission/{requestID}/reply", "post"),
            ("/question/{requestID}/reply", "post"),
        ] {
            let operations = paths
                .get(path)
                .ok_or_else(|| OpenCodeWireError::invalid(path, "required path is missing"))?;
            let operations = object(operations, path)?;
            if !operations.contains_key(method) {
                return Err(OpenCodeWireError::invalid(
                    format!("{path}.{method}"),
                    "required operation is missing",
                ));
            }
        }
        Ok(())
    }
}
