use gatehouse_wire::AgentToolKind;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Clone, Serialize)]
pub struct McpToolDefinition {
    pub name: &'static str,
    pub description: &'static str,
    #[serde(rename = "inputSchema")]
    pub input_schema: Value,
}

#[allow(clippy::too_many_lines)] // Static JSON schema catalog for all 7 MCP tools.
pub fn tool_definition(tool: AgentToolKind) -> McpToolDefinition {
    match tool {
        AgentToolKind::ListSessions => McpToolDefinition {
            name: tool.mcp_name(),
            description: "List sessions currently authorized for this session.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "include_stopped": { "type": "boolean", "default": false },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100 }
                }
            }),
        },
        AgentToolKind::ReadSessionTranscript => McpToolDefinition {
            name: tool.mcp_name(),
            description: "Read a bounded paginated transcript slice from an authorized session.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["session_id"],
                "properties": {
                    "session_id": { "type": "string" },
                    "after_sequence": { "type": "integer", "minimum": 0, "default": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200 },
                    "include_tools": { "type": "boolean", "default": false }
                }
            }),
        },
        AgentToolKind::ReadSessionFiles => McpToolDefinition {
            name: tool.mcp_name(),
            description: "Read-only file inspection (list, stat, read) in an authorized session workspace.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["session_id", "operation"],
                "properties": {
                    "session_id": { "type": "string" },
                    "operation": { "type": "string", "enum": ["list", "stat", "read"] },
                    "path": { "type": "string", "default": "" },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 56000 }
                }
            }),
        },
        AgentToolKind::SendSessionMessage => McpToolDefinition {
            name: tool.mcp_name(),
            description: "Send, steer, or queue a follow-up message on another authorized session.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["session_id", "text"],
                "properties": {
                    "session_id": { "type": "string" },
                    "text": { "type": "string", "minLength": 1, "maxLength": 32768 },
                    "delivery": { "type": "string", "enum": ["send", "steer", "followup"], "default": "send" }
                }
            }),
        },
        AgentToolKind::LaunchChildSession => McpToolDefinition {
            name: tool.mcp_name(),
            description: "Launch an authorized child session on a registered orchestrator machine.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["profile_id", "machine_id", "harness", "workspace_path"],
                "properties": {
                    "profile_id": { "type": "string" },
                    "machine_id": { "type": "string" },
                    "harness": { "type": "string", "enum": ["claude", "codex", "opencode", "antigravity"] },
                    "workspace_path": { "type": "string" },
                    "model": { "type": "string" },
                    "account_id": { "type": "string" },
                    "approval_policy": { "type": "string" },
                    "initial_prompt": { "type": "string" }
                }
            }),
        },
        AgentToolKind::LaunchJitOrchestrator => McpToolDefinition {
            name: tool.mcp_name(),
            description: "Provision an authorized on-demand JIT orchestrator and launch a child session on it.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["template_id", "harness"],
                "properties": {
                    "template_id": { "type": "string" },
                    "harness": { "type": "string", "enum": ["claude", "codex", "opencode", "antigravity"] },
                    "workspace_path": { "type": "string" },
                    "model": { "type": "string" },
                    "account_id": { "type": "string" },
                    "approval_policy": { "type": "string" },
                    "initial_prompt": { "type": "string" },
                    "wait_for_ready": { "type": "boolean", "default": true },
                    "wait_ready_timeout_secs": { "type": "integer", "minimum": 1, "maximum": 300 }
                }
            }),
        },
        AgentToolKind::StopChildSession => McpToolDefinition {
            name: tool.mcp_name(),
            description: "Stop a child or descendant session spawned by this session.",
            input_schema: json!({
                "type": "object",
                "additionalProperties": false,
                "required": ["session_id"],
                "properties": {
                    "session_id": { "type": "string" }
                }
            }),
        },
    }
}
