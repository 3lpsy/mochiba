use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use gatehouse_wire::{AgentToolKind, AgentToolRpcRequest, AgentToolRpcResponse};
use http::StatusCode;
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::AgentToolUpstream;
use super::direct_refresh::{
    TokenState, add_pem_bundle, decode_rpc, next_refresh_delay, now_unix, rotate_token_inner,
    run_proactive_refresh_loop,
};
use crate::McpError;

const DIRECT_TIMEOUT: Duration = Duration::from_secs(315);

/// Direct HTTPS/HTTP upstream to Gatehouse `/api/v1/agent-tools/{rpc,refresh}` with live rotation.
pub struct DirectGatehouseUpstream {
    rpc_url: Url,
    refresh_url: Url,
    client: reqwest::Client,
    state: Arc<RwLock<TokenState>>,
    cancel: CancellationToken,
}

impl Drop for DirectGatehouseUpstream {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl DirectGatehouseUpstream {
    pub fn new(
        base_endpoint: &Url,
        initial_token: SecretString,
        ca_file: Option<&Path>,
        initial_expires_at: Option<u64>,
    ) -> Result<Self, McpError> {
        Self::new_with_ca_pem(
            base_endpoint,
            initial_token,
            ca_file,
            None,
            initial_expires_at,
        )
    }

    pub fn new_with_ca_pem(
        base_endpoint: &Url,
        initial_token: SecretString,
        ca_file: Option<&Path>,
        ca_pem_b64: Option<&str>,
        initial_expires_at: Option<u64>,
    ) -> Result<Self, McpError> {
        let scheme = base_endpoint.scheme();
        if scheme != "https"
            && !(scheme == "http"
                && matches!(base_endpoint.host_str(), Some("127.0.0.1" | "localhost")))
        {
            return Err(McpError::Invalid(
                "direct agent tools endpoint must use https:// (or loopback http://)".into(),
            ));
        }
        let mut builder = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(DIRECT_TIMEOUT);
        if let Some(ca_path) = ca_file {
            let pem = std::fs::read(ca_path).map_err(|e| McpError::io("read MCP CA bundle", e))?;
            builder = add_pem_bundle(builder, &pem)?;
        }
        if let Some(encoded) = ca_pem_b64.map(str::trim).filter(|s| !s.is_empty()) {
            let pem = base64::engine::general_purpose::STANDARD
                .decode(encoded)
                .map_err(|e| McpError::Invalid(format!("invalid CA PEM base64: {e}")))?;
            builder = add_pem_bundle(builder, &pem)?;
        }
        let client = builder
            .build()
            .map_err(|e| McpError::Upstream(e.to_string()))?;
        let base_str = base_endpoint.as_str().trim_end_matches('/');
        let rpc_url = Url::parse(&format!("{base_str}/api/v1/agent-tools/rpc"))
            .map_err(|e| McpError::Invalid(e.to_string()))?;
        let refresh_url = Url::parse(&format!("{base_str}/api/v1/agent-tools/refresh"))
            .map_err(|e| McpError::Invalid(e.to_string()))?;
        let state = Arc::new(RwLock::new(TokenState {
            token: initial_token,
            issued_at: now_unix(),
            expires_at: initial_expires_at,
        }));
        let cancel = CancellationToken::new();
        if initial_expires_at.is_some()
            && let Ok(handle) = tokio::runtime::Handle::try_current()
        {
            handle.spawn(run_proactive_refresh_loop(
                client.clone(),
                refresh_url.clone(),
                Arc::clone(&state),
                cancel.clone(),
            ));
        }
        Ok(Self {
            rpc_url,
            refresh_url,
            client,
            state,
            cancel,
        })
    }

    async fn maybe_refresh_proactive(&self) {
        let should_refresh = {
            let guard = self.state.read().await;
            next_refresh_delay(&guard) == Some(Duration::ZERO)
        };
        if should_refresh {
            let _ = self.rotate_token().await;
        }
    }

    pub async fn rotate_token(&self) -> Result<(), McpError> {
        rotate_token_inner(&self.client, &self.refresh_url, &self.state).await
    }

    async fn send_rpc(&self, req: &AgentToolRpcRequest) -> Result<AgentToolRpcResponse, McpError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::McpRequest,
            async {
                self.maybe_refresh_proactive().await;
                let token = self.state.read().await.token.clone();
                let resp = self.post_rpc(&token, req).await?;
                if resp.status() == StatusCode::UNAUTHORIZED && self.rotate_token().await.is_ok() {
                    let fresh = self.state.read().await.token.clone();
                    let retry = self.post_rpc(&fresh, req).await?;
                    return decode_rpc(retry).await;
                }
                decode_rpc(resp).await
            },
        )
        .await
    }

    async fn post_rpc(
        &self,
        token: &SecretString,
        req: &AgentToolRpcRequest,
    ) -> Result<reqwest::Response, McpError> {
        self.client
            .post(self.rpc_url.clone())
            .bearer_auth(token.expose_secret())
            .json(req)
            .send()
            .await
            .map_err(|e| McpError::Upstream(e.without_url().to_string()))
    }
}

#[async_trait]
impl AgentToolUpstream for DirectGatehouseUpstream {
    async fn list_tools(&self) -> Result<Vec<AgentToolKind>, McpError> {
        match self.send_rpc(&AgentToolRpcRequest::ListTools).await? {
            AgentToolRpcResponse::Tools { tools } => Ok(tools),
            AgentToolRpcResponse::CallResult { .. } => Err(McpError::Upstream(
                "unexpected response to ListTools".into(),
            )),
        }
    }

    async fn call_tool(
        &self,
        tool: AgentToolKind,
        arguments: Value,
    ) -> Result<AgentToolRpcResponse, McpError> {
        self.send_rpc(&AgentToolRpcRequest::CallTool { tool, arguments })
            .await
    }
}
