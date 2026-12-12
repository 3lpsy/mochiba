use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use bytes::Bytes;
use gatehouse_wire::{AgentToolKind, AgentToolRpcResponse};
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use orch_runtime::SecretString;
use serde_json::{Value, json};
use tokio::net::UnixStream;

use super::AgentToolUpstream;
use crate::McpError;
use crate::protocol::{JsonRpcRequest, JsonRpcResponse, MAX_RESPONSE_BYTES};

pub(super) const UPSTREAM_TIMEOUT: Duration = Duration::from_secs(315);

/// HTTP/1.1 over Unix domain socket client forwarding MCP JSON-RPC to the orchestrator bridge.
pub struct UdsUpstream {
    socket_path: PathBuf,
    token: SecretString,
}

impl UdsUpstream {
    pub fn new(socket_path: PathBuf, token: SecretString) -> Self {
        Self { socket_path, token }
    }

    pub async fn send_jsonrpc(
        &self,
        request: &JsonRpcRequest,
    ) -> Result<JsonRpcResponse, McpError> {
        let payload = serde_json::to_vec(request).map_err(|e| McpError::Invalid(e.to_string()))?;
        let bytes = tokio::time::timeout(UPSTREAM_TIMEOUT, self.post_mcp(Bytes::from(payload)))
            .await
            .map_err(|_| McpError::Upstream("UDS MCP bridge request timed out".into()))??;
        serde_json::from_slice(&bytes)
            .map_err(|_| McpError::Upstream("invalid JSON-RPC response from UDS bridge".into()))
    }

    async fn post_mcp(&self, body: Bytes) -> Result<Vec<u8>, McpError> {
        let stream = UnixStream::connect(&self.socket_path)
            .await
            .map_err(|e| McpError::io("connect to MCP UDS socket", e))?;
        let (mut sender, conn) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| McpError::Upstream(format!("UDS HTTP handshake failed: {e}")))?;
        let conn_task = tokio::spawn(async move {
            let _ = conn.await;
        });
        let req = Request::builder()
            .method(Method::POST)
            .uri("/mcp")
            .header(header::HOST, "localhost")
            .header(header::CONTENT_TYPE, "application/json")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", self.token.expose_secret()),
            )
            .body(Full::new(body))
            .map_err(|e| McpError::Invalid(e.to_string()))?;
        let resp = sender
            .send_request(req)
            .await
            .map_err(|e| McpError::Upstream(format!("UDS request failed: {e}")))?;
        let status = resp.status();
        let bytes = read_bounded(resp.into_body()).await;
        conn_task.abort();
        let bytes = bytes?;
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(McpError::Unauthorized);
        }
        if !status.is_success() {
            return Err(McpError::Upstream(format!(
                "bridge returned HTTP {}",
                status.as_u16()
            )));
        }
        Ok(bytes)
    }
}

#[async_trait]
impl AgentToolUpstream for UdsUpstream {
    async fn list_tools(&self) -> Result<Vec<AgentToolKind>, McpError> {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/list".into(),
            params: None,
        };
        let resp = self.send_jsonrpc(&req).await?;
        parse_tools_list(&resp)
    }

    async fn call_tool(
        &self,
        tool: AgentToolKind,
        arguments: Value,
    ) -> Result<AgentToolRpcResponse, McpError> {
        let req = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "tools/call".into(),
            params: Some(json!({ "name": tool.mcp_name(), "arguments": arguments })),
        };
        let resp = self.send_jsonrpc(&req).await?;
        parse_call_result(&resp)
    }
}

pub(super) fn parse_tools_list(resp: &JsonRpcResponse) -> Result<Vec<AgentToolKind>, McpError> {
    if resp.error.is_some() {
        return Err(McpError::Upstream("tools/list failed".into()));
    }
    let tools = resp
        .result
        .as_ref()
        .and_then(|v| v.get("tools"))
        .and_then(Value::as_array)
        .ok_or_else(|| McpError::Upstream("malformed tools/list response".into()))?;
    Ok(tools
        .iter()
        .filter_map(|item| item.get("name").and_then(Value::as_str))
        .filter_map(AgentToolKind::from_mcp_name)
        .collect())
}

pub(super) fn parse_call_result(resp: &JsonRpcResponse) -> Result<AgentToolRpcResponse, McpError> {
    if let Some(err) = &resp.error {
        return Ok(AgentToolRpcResponse::CallResult {
            is_error: true,
            content: json!({ "error": err.message }),
        });
    }
    let result = resp
        .result
        .as_ref()
        .ok_or_else(|| McpError::Upstream("missing tools/call result".into()))?;
    let is_error = result
        .get("isError")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|item| item.get("text"))
        .and_then(Value::as_str)
        .unwrap_or("{}");
    let content = serde_json::from_str(text).unwrap_or_else(|_| Value::String(text.to_owned()));
    Ok(AgentToolRpcResponse::CallResult { is_error, content })
}

async fn read_bounded(mut body: hyper::body::Incoming) -> Result<Vec<u8>, McpError> {
    let mut output = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| McpError::Upstream(e.to_string()))?;
        if let Some(chunk) = frame.data_ref() {
            if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(output.len()) {
                return Err(McpError::FrameTooLarge);
            }
            output.extend_from_slice(chunk);
        }
    }
    Ok(output)
}
