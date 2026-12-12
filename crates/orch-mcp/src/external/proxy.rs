use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::net::{TcpListener, UnixListener};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::McpError;
use crate::external::framing::json_rpc_error;
use crate::external::policy::{McpToolFilter, ensure_single_jsonrpc_request};
use crate::external::proxy_http::{ProxyState, proxy_router};
use crate::protocol::{INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST};

/// Upstream JSON-RPC forwarder for governed external MCP servers.
#[async_trait]
pub trait ExternalMcpUpstream: Send + Sync {
    async fn forward(&self, request: Value) -> Result<Option<Value>, McpError>;
    async fn shutdown(&self) {}
}

#[derive(Debug, Clone)]
pub struct ExternalMcpProxyConfig {
    pub session_id: String,
    pub server_id: String,
    pub filter: McpToolFilter,
    pub timeout: Duration,
}

/// Lifecycle handle for a per-session external MCP governance proxy (loopback or mode-0600 UDS).
pub struct ExternalMcpProxyHandle {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    upstream: Arc<dyn ExternalMcpUpstream>,
    socket_path: Option<PathBuf>,
    local_addr: Option<SocketAddr>,
}

impl ExternalMcpProxyHandle {
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.local_addr
    }

    pub fn socket_path(&self) -> Option<&Path> {
        self.socket_path.as_deref()
    }

    pub async fn shutdown(&mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
        self.upstream.shutdown().await;
        if let Some(path) = self.socket_path.as_deref() {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl Drop for ExternalMcpProxyHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        if let Some(path) = self.socket_path.as_deref() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Applies single-object envelope validation, tool filtering, timeout bounds, and metadata-only audit.
pub async fn govern_request(
    upstream: &dyn ExternalMcpUpstream,
    config: &ExternalMcpProxyConfig,
    request: Value,
) -> Result<Option<Value>, McpError> {
    let id = request.get("id").cloned();
    let method = match ensure_single_jsonrpc_request(&request) {
        Ok(method) => method.to_owned(),
        Err(reason) => return Ok(Some(json_rpc_error(id, INVALID_REQUEST, reason))),
    };
    let started = Instant::now();
    let tool_name = match config.filter.ensure_tool_call_allowed(&request) {
        Ok(name) => name,
        Err(reason) => {
            tracing::info!(
                session_id = %config.session_id,
                mcp_server_id = %config.server_id,
                method = %method,
                outcome = "denied",
                latency_ms = started.elapsed().as_millis(),
                "external MCP tool call denied by policy"
            );
            return Ok(Some(json_rpc_error(id, INVALID_PARAMS, &reason)));
        }
    };
    let forwarded = match tokio::time::timeout(config.timeout, upstream.forward(request)).await {
        Ok(Ok(resp)) => resp,
        Ok(Err(err)) => {
            tracing::info!(
                session_id = %config.session_id,
                mcp_server_id = %config.server_id,
                method = %method,
                tool_name = tool_name.as_deref().unwrap_or(""),
                outcome = "upstream_error",
                latency_ms = started.elapsed().as_millis(),
                "external MCP upstream error"
            );
            return Ok(Some(json_rpc_error(id, INTERNAL_ERROR, &err.to_string())));
        }
        Err(_) => {
            tracing::info!(
                session_id = %config.session_id,
                mcp_server_id = %config.server_id,
                method = %method,
                tool_name = tool_name.as_deref().unwrap_or(""),
                outcome = "timeout",
                latency_ms = started.elapsed().as_millis(),
                "external MCP call timed out"
            );
            return Ok(Some(json_rpc_error(
                id,
                INTERNAL_ERROR,
                "external MCP request timed out",
            )));
        }
    };
    let Some(mut response) = forwarded else {
        return Ok(None);
    };
    if method == "tools/list" {
        config.filter.filter_tools_list_response(&mut response);
    }
    tracing::info!(
        session_id = %config.session_id,
        mcp_server_id = %config.server_id,
        method = %method,
        tool_name = tool_name.as_deref().unwrap_or(""),
        outcome = "ok",
        latency_ms = started.elapsed().as_millis(),
        "external MCP request completed"
    );
    Ok(Some(response))
}

/// Starts a loopback (`127.0.0.1:0`) external MCP governance proxy guarded by an ephemeral bearer token.
pub async fn start_external_loopback_proxy(
    upstream: Arc<dyn ExternalMcpUpstream>,
    token: SecretString,
    config: ExternalMcpProxyConfig,
) -> Result<ExternalMcpProxyHandle, McpError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| McpError::io("bind external MCP loopback proxy", e))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| McpError::io("read external MCP loopback address", e))?;
    let cancel = CancellationToken::new();
    let app = proxy_router(ProxyState {
        upstream: Arc::clone(&upstream),
        token,
        config,
    });
    let shutdown = cancel.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await;
    });
    Ok(ExternalMcpProxyHandle {
        cancel,
        task: Some(task),
        upstream,
        socket_path: None,
        local_addr: Some(local_addr),
    })
}

/// Starts a mode-0600 Unix domain socket external MCP governance proxy so secrets stay on the host.
pub async fn start_external_uds_proxy(
    socket_path: PathBuf,
    upstream: Arc<dyn ExternalMcpUpstream>,
    token: SecretString,
    config: ExternalMcpProxyConfig,
) -> Result<ExternalMcpProxyHandle, McpError> {
    if socket_path.exists() {
        let _ = std::fs::remove_file(&socket_path);
    }
    let listener = UnixListener::bind(&socket_path)
        .map_err(|e| McpError::io("bind external MCP UDS proxy", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| McpError::io("chmod external MCP UDS socket", e))?;
    }
    let cancel = CancellationToken::new();
    let app = proxy_router(ProxyState {
        upstream: Arc::clone(&upstream),
        token,
        config,
    });
    let shutdown = cancel.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await;
    });
    Ok(ExternalMcpProxyHandle {
        cancel,
        task: Some(task),
        upstream,
        socket_path: Some(socket_path),
        local_addr: None,
    })
}
