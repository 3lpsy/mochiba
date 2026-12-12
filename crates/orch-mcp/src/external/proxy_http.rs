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
use serde_json::Value;
use subtle::ConstantTimeEq;

use crate::external::policy::ensure_single_jsonrpc_request;
use crate::external::proxy::{ExternalMcpProxyConfig, ExternalMcpUpstream, govern_request};
use crate::protocol::{MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES};
use crate::transport::is_valid_host_and_origin;

#[derive(Clone)]
pub(super) struct ProxyState {
    pub upstream: Arc<dyn ExternalMcpUpstream>,
    pub token: SecretString,
    pub config: ExternalMcpProxyConfig,
}

pub(super) fn proxy_router(state: ProxyState) -> Router {
    Router::new()
        .route("/mcp", post(handle_external_mcp_post))
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BYTES))
        .with_state(state)
}

async fn handle_external_mcp_post(
    State(state): State<ProxyState>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    if !is_valid_host_and_origin(&headers) {
        return (StatusCode::FORBIDDEN, "forbidden host or origin").into_response();
    }
    if !is_valid_bearer(&headers, &state.token) {
        return (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
    }
    if body.len() > MAX_REQUEST_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, "payload too large").into_response();
    }
    let Ok(request) = serde_json::from_slice::<Value>(&body) else {
        return (StatusCode::BAD_REQUEST, "invalid JSON-RPC request").into_response();
    };
    if ensure_single_jsonrpc_request(&request).is_err() {
        return (StatusCode::BAD_REQUEST, "invalid JSON-RPC 2.0 envelope").into_response();
    }
    match govern_request(state.upstream.as_ref(), &state.config, request).await {
        Ok(Some(response)) => match serde_json::to_vec(&response) {
            Ok(bytes) if bytes.len() <= MAX_RESPONSE_BYTES => (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                bytes,
            )
                .into_response(),
            Ok(_) => (StatusCode::BAD_GATEWAY, "response too large").into_response(),
            Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "encoding error").into_response(),
        },
        Ok(None) => StatusCode::ACCEPTED.into_response(),
        Err(_) => (StatusCode::BAD_GATEWAY, "external MCP proxy error").into_response(),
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
