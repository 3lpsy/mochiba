use std::collections::BTreeSet;

use serde_json::Value;

use crate::McpError;

const MAX_METHOD_BYTES: usize = 128;

/// Enforces a single JSON-RPC 2.0 request object (rejecting batch arrays and malformed envelopes).
pub fn ensure_single_jsonrpc_request(request: &Value) -> Result<&str, &'static str> {
    let Some(obj) = request.as_object() else {
        return Err("JSON-RPC 2.0 request must be a single object (batches are unsupported)");
    };
    if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err("invalid JSON-RPC 2.0 version");
    }
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        return Err("missing JSON-RPC 2.0 method");
    };
    if method.is_empty() || method.len() > MAX_METHOD_BYTES || method.chars().any(char::is_control)
    {
        return Err("invalid JSON-RPC 2.0 method");
    }
    Ok(method)
}

/// Uniform tool allow/deny filter enforcing `denied_tools` precedence over `allowed_tools`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpToolFilter {
    pub allowed_tools: BTreeSet<String>,
    pub denied_tools: BTreeSet<String>,
}

impl McpToolFilter {
    pub fn from_lists(allowed: &[String], denied: &[String]) -> Self {
        Self {
            allowed_tools: allowed.iter().cloned().collect(),
            denied_tools: denied.iter().cloned().collect(),
        }
    }

    /// Returns true iff the tool is not denied and either `allowed_tools` is empty or includes it.
    pub fn is_tool_allowed(&self, name: &str) -> bool {
        !self.denied_tools.contains(name)
            && (self.allowed_tools.is_empty() || self.allowed_tools.contains(name))
    }

    /// Removes disallowed tools from a JSON-RPC `tools/list` response in place.
    pub fn filter_tools_list_response(&self, response: &mut Value) {
        let Some(tools) = response
            .get_mut("result")
            .and_then(|r| r.get_mut("tools"))
            .and_then(Value::as_array_mut)
        else {
            return;
        };
        tools.retain(|entry| {
            entry
                .get("name")
                .and_then(Value::as_str)
                .is_some_and(|name| self.is_tool_allowed(name))
        });
    }

    /// Checks a single JSON-RPC 2.0 request; returns `Ok(Some(tool_name))` for allowed `tools/call`,
    /// `Ok(None)` for other valid methods, or `Err(reason)` if disallowed or malformed.
    pub fn ensure_tool_call_allowed(&self, request: &Value) -> Result<Option<String>, String> {
        let method = ensure_single_jsonrpc_request(request).map_err(str::to_owned)?;
        if method != "tools/call" {
            return Ok(None);
        }
        let Some(name) = request
            .get("params")
            .and_then(|p| p.get("name"))
            .and_then(Value::as_str)
        else {
            return Err("missing tool name in tools/call".into());
        };
        if !self.is_tool_allowed(name) {
            return Err(format!("tool '{name}' is not permitted by policy"));
        }
        Ok(Some(name.to_owned()))
    }
}

/// Validates a stdio MCP command path and argument vector for direct `execve` without a shell.
pub fn ensure_safe_stdio_command(command: &str, args: &[String]) -> Result<(), McpError> {
    gatehouse_wire::ensure_safe_stdio_command(command, args)
        .map_err(|err| McpError::Invalid(format!("unsafe stdio MCP command: {err}")))
}
