use async_trait::async_trait;
use gatehouse_wire::{AgentToolKind, AgentToolRpcResponse};
use http::StatusCode;
use orch_runtime::SecretString;
use serde_json::{Value, json};
use url::Url;

use super::AgentToolUpstream;
use super::http::{UPSTREAM_TIMEOUT, parse_call_result, parse_tools_list};
use crate::McpError;
use crate::protocol::{JsonRpcRequest, JsonRpcResponse, MAX_RESPONSE_BYTES};

/// Loopback HTTP client forwarding MCP JSON-RPC to the orchestrator's `127.0.0.1` bridge.
pub struct TcpMcpUpstream {
    endpoint: Url,
    token: SecretString,
    client: reqwest::Client,
}

impl TcpMcpUpstream {
    pub fn new(endpoint: Url, token: SecretString) -> Result<Self, McpError> {
        if endpoint.scheme() != "http"
            || !matches!(
                endpoint.host_str(),
                Some("127.0.0.1" | "localhost" | "[::1]")
            )
        {
            return Err(McpError::Invalid(
                "local MCP upstream must use loopback http://".into(),
            ));
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(UPSTREAM_TIMEOUT)
            .build()
            .map_err(|e| McpError::Upstream(e.to_string()))?;
        Ok(Self {
            endpoint,
            token,
            client,
        })
    }

    pub async fn send_jsonrpc(
        &self,
        request: &JsonRpcRequest,
    ) -> Result<JsonRpcResponse, McpError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::McpRequest,
            async {
                let resp = self
                    .client
                    .post(self.endpoint.clone())
                    .bearer_auth(self.token.expose_secret())
                    .json(request)
                    .send()
                    .await
                    .map_err(|e| McpError::Upstream(e.without_url().to_string()))?;
                if resp.status() == StatusCode::UNAUTHORIZED
                    || resp.status() == StatusCode::FORBIDDEN
                {
                    return Err(McpError::Unauthorized);
                }
                if !resp.status().is_success() {
                    return Err(McpError::Upstream(format!(
                        "bridge returned HTTP {}",
                        resp.status().as_u16()
                    )));
                }
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| McpError::Upstream(e.without_url().to_string()))?;
                if bytes.len() > MAX_RESPONSE_BYTES {
                    return Err(McpError::FrameTooLarge);
                }
                serde_json::from_slice(&bytes)
                    .map_err(|_| McpError::Upstream("invalid JSON-RPC response".into()))
            },
        )
        .await
    }
}

#[async_trait]
impl AgentToolUpstream for TcpMcpUpstream {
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
