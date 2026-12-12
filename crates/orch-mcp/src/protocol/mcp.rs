use gatehouse_wire::{AgentToolKind, AgentToolRpcResponse};
use serde::Deserialize;
use serde_json::{Value, json};

use super::jsonrpc::{
    INTERNAL_ERROR, INVALID_PARAMS, JsonRpcRequest, JsonRpcResponse, METHOD_NOT_FOUND,
};
use crate::tools::tool_definition;
use crate::upstream::AgentToolUpstream;

const SUPPORTED_VERSIONS: [&str; 2] = ["2025-03-26", "2024-11-05"];

#[derive(Deserialize)]
struct InitializeParams {
    #[serde(default, rename = "protocolVersion")]
    protocol_version: Option<String>,
}

#[derive(Deserialize)]
struct CallToolParams {
    name: String,
    #[serde(default)]
    arguments: Value,
}

/// Processes a single JSON-RPC 2.0 MCP message; returns `None` for notifications.
pub async fn handle_jsonrpc_message(
    upstream: &dyn AgentToolUpstream,
    request: JsonRpcRequest,
) -> Option<JsonRpcResponse> {
    let is_notification = request.id.is_none();
    if request.method == "notifications/initialized" || request.method.starts_with("notifications/")
    {
        return None;
    }
    let response = match request.method.as_str() {
        "initialize" => handle_initialize(request.id.clone(), request.params),
        "ping" => JsonRpcResponse::ok(request.id.clone(), json!({})),
        "tools/list" => handle_list_tools(upstream, request.id.clone()).await,
        "tools/call" => handle_call_tool(upstream, request.id.clone(), request.params).await,
        _ => JsonRpcResponse::err(request.id.clone(), METHOD_NOT_FOUND, "method not supported"),
    };
    if is_notification {
        None
    } else {
        Some(response)
    }
}

fn handle_initialize(id: Option<Value>, params: Option<Value>) -> JsonRpcResponse {
    let requested = params
        .and_then(|v| serde_json::from_value::<InitializeParams>(v).ok())
        .and_then(|p| p.protocol_version);
    let negotiated = requested
        .as_deref()
        .filter(|v| SUPPORTED_VERSIONS.contains(v))
        .unwrap_or(SUPPORTED_VERSIONS[0]);
    JsonRpcResponse::ok(
        id,
        json!({
            "protocolVersion": negotiated,
            "capabilities": {
                "tools": { "listChanged": false }
            },
            "serverInfo": {
                "name": "mochiba-mcp",
                "version": env!("CARGO_PKG_VERSION")
            }
        }),
    )
}

async fn handle_list_tools(upstream: &dyn AgentToolUpstream, id: Option<Value>) -> JsonRpcResponse {
    match upstream.list_tools().await {
        Ok(tools) => {
            let defs: Vec<_> = tools.into_iter().map(tool_definition).collect();
            JsonRpcResponse::ok(id, json!({ "tools": defs }))
        }
        Err(_) => JsonRpcResponse::err(id, INTERNAL_ERROR, "unable to query authorized tools"),
    }
}

async fn handle_call_tool(
    upstream: &dyn AgentToolUpstream,
    id: Option<Value>,
    params: Option<Value>,
) -> JsonRpcResponse {
    let Some(params) = params else {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "missing params");
    };
    let Ok(call) = serde_json::from_value::<CallToolParams>(params) else {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "invalid tool call parameters");
    };
    let Some(tool) = AgentToolKind::from_mcp_name(&call.name) else {
        return JsonRpcResponse::err(id, INVALID_PARAMS, "unknown tool name");
    };
    match upstream.call_tool(tool, call.arguments).await {
        Ok(AgentToolRpcResponse::CallResult { is_error, content }) => {
            let text = serde_json::to_string(&content)
                .unwrap_or_else(|_| "{\"error\":\"encoding failed\"}".into());
            JsonRpcResponse::ok(
                id,
                json!({
                    "content": [{ "type": "text", "text": text }],
                    "isError": is_error,
                }),
            )
        }
        Ok(AgentToolRpcResponse::Tools { .. }) => {
            JsonRpcResponse::err(id, INTERNAL_ERROR, "unexpected upstream response")
        }
        Err(_) => JsonRpcResponse::ok(
            id,
            json!({
                "content": [{ "type": "text", "text": "{\"error\":\"tool call failed or unauthorized\"}" }],
                "isError": true,
            }),
        ),
    }
}
