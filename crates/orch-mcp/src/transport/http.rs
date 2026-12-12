use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::{
    Router,
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::IntoResponse,
    routing::post,
};
use orch_runtime::SecretString;
use subtle::ConstantTimeEq;
use tokio::net::{TcpListener, UnixListener};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::McpError;
use crate::protocol::{MAX_REQUEST_BYTES, handle_jsonrpc_message, parse_request};
use crate::upstream::AgentToolUpstream;

#[derive(Clone)]
struct BridgeState {
    upstream: Arc<dyn AgentToolUpstream>,
    token: SecretString,
}

/// Lifecycle handle for a session-scoped MCP bridge; cleans up listeners and UDS files on drop.
pub struct SessionBridgeHandle {
    cancel: CancellationToken,
    task: Option<JoinHandle<()>>,
    socket_path: Option<PathBuf>,
    local_addr: Option<SocketAddr>,
}

impl SessionBridgeHandle {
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
        cleanup_socket(self.socket_path.as_deref());
    }
}

impl Drop for SessionBridgeHandle {
    fn drop(&mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            task.abort();
        }
        cleanup_socket(self.socket_path.as_deref());
    }
}

fn cleanup_socket(path: Option<&Path>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

/// Starts an authenticated Streamable-HTTP MCP server on `127.0.0.1:0`.
pub async fn start_loopback_http_bridge(
    upstream: Arc<dyn AgentToolUpstream>,
    token: SecretString,
) -> Result<SessionBridgeHandle, McpError> {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| McpError::io("bind loopback MCP listener", e))?;
    let local_addr = listener
        .local_addr()
        .map_err(|e| McpError::io("read loopback MCP address", e))?;
    let cancel = CancellationToken::new();
    let app = bridge_router(BridgeState { upstream, token });
    let shutdown = cancel.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await;
    });
    Ok(SessionBridgeHandle {
        cancel,
        task: Some(task),
        socket_path: None,
        local_addr: Some(local_addr),
    })
}

/// Starts an authenticated Streamable-HTTP MCP server on a mode-0600 Unix domain socket.
pub async fn start_uds_http_bridge(
    socket_path: PathBuf,
    upstream: Arc<dyn AgentToolUpstream>,
    token: SecretString,
) -> Result<SessionBridgeHandle, McpError> {
    if socket_path.exists() {
        let _ = std::fs::remove_file(&socket_path);
    }
    let listener =
        UnixListener::bind(&socket_path).map_err(|e| McpError::io("bind MCP UDS listener", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| McpError::io("chmod MCP UDS socket", e))?;
    }
    let cancel = CancellationToken::new();
    let app = bridge_router(BridgeState { upstream, token });
    let shutdown = cancel.clone();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await;
    });
    Ok(SessionBridgeHandle {
        cancel,
        task: Some(task),
        socket_path: Some(socket_path),
        local_addr: None,
    })
}

fn bridge_router(state: BridgeState) -> Router {
    Router::new()
        .route("/mcp", post(handle_mcp_post))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

async fn handle_mcp_post(
    State(state): State<BridgeState>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !is_valid_host_and_origin(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden host or origin").into_response();
    }
    if !is_valid_bearer(&headers, &state.token) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    let request = match parse_request(&body) {
        Ok(req) => req,
        Err(McpError::FrameTooLarge) => {
            return (StatusCode::PAYLOAD_TOO_LARGE, "payload too large").into_response();
        }
        Err(_) => return (StatusCode::BAD_REQUEST, "invalid JSON-RPC request").into_response(),
    };
    match handle_jsonrpc_message(state.upstream.as_ref(), request).await {
        Some(response) => match serde_json::to_vec(&response) {
            Ok(bytes) => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                bytes,
            )
                .into_response(),
            Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "encoding error").into_response(),
        },
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn is_valid_bearer(headers: &HeaderMap, expected: &SecretString) -> bool {
    let Some(provided) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    else {
        return false;
    };
    let expected_bytes = expected.expose_secret().as_bytes();
    let provided_bytes = provided.as_bytes();
    expected_bytes.len() == provided_bytes.len() && bool::from(expected_bytes.ct_eq(provided_bytes))
}

pub(crate) fn is_valid_host_and_origin(headers: &HeaderMap) -> bool {
    let mut hosts = headers.get_all(header::HOST).iter();
    if let Some(first_host) = hosts.next() {
        if hosts.next().is_some() {
            return false;
        }
        let Ok(host) = first_host.to_str() else {
            return false;
        };
        let host_only = host
            .strip_prefix('[')
            .and_then(|rest| rest.split(']').next())
            .unwrap_or_else(|| host.split(':').next().unwrap_or(host));
        if !matches!(host_only, "localhost" | "127.0.0.1" | "::1") {
            return false;
        }
    }
    for origin_val in headers.get_all(header::ORIGIN) {
        let Ok(origin) = origin_val.to_str() else {
            return false;
        };
        if !origin.is_empty() {
            let Ok(url) = url::Url::parse(origin) else {
                return false;
            };
            if !matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")) {
                return false;
            }
        }
    }
    true
}
