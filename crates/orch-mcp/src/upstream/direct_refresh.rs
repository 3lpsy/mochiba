use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gatehouse_wire::{AgentToolRpcResponse, AgentToolTokenRefreshResponse};
use http::StatusCode;
use orch_runtime::SecretString;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::McpError;
use crate::protocol::MAX_RESPONSE_BYTES;

pub(super) struct TokenState {
    pub token: SecretString,
    pub issued_at: u64,
    pub expires_at: Option<u64>,
}

pub(super) fn add_pem_bundle(
    mut builder: reqwest::ClientBuilder,
    pem: &[u8],
) -> Result<reqwest::ClientBuilder, McpError> {
    let certs = reqwest::Certificate::from_pem_bundle(pem)
        .map_err(|e| McpError::Invalid(format!("invalid CA PEM bundle: {e}")))?;
    if certs.is_empty() {
        return Err(McpError::Invalid(
            "CA PEM bundle contained no certificates".into(),
        ));
    }
    for cert in certs {
        builder = builder.add_root_certificate(cert);
    }
    Ok(builder)
}

pub(super) async fn run_proactive_refresh_loop(
    client: reqwest::Client,
    refresh_url: Url,
    state: Arc<RwLock<TokenState>>,
    cancel: CancellationToken,
) {
    loop {
        let delay = {
            let guard = state.read().await;
            next_refresh_delay(&guard)
        };
        let Some(wait) = delay else {
            return;
        };
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(wait) => {}
        }
        match rotate_token_inner(&client, &refresh_url, &state).await {
            Ok(()) => {}
            Err(McpError::Unauthorized) => return,
            Err(_) => {
                tokio::select! {
                    () = cancel.cancelled() => return,
                    () = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
        }
    }
}

pub(super) fn next_refresh_delay(state: &TokenState) -> Option<Duration> {
    let exp = state.expires_at?;
    let now = now_unix();
    let ttl = exp.saturating_sub(state.issued_at).max(1);
    let threshold = state.issued_at.saturating_add((ttl * 3) / 4);
    Some(Duration::from_secs(threshold.saturating_sub(now)))
}

pub(super) async fn rotate_token_inner(
    client: &reqwest::Client,
    refresh_url: &Url,
    state: &RwLock<TokenState>,
) -> Result<(), McpError> {
    gatehouse_trace_context::operation_result(
        gatehouse_trace_context::Operation::McpTokenRefresh,
        rotate_token(client, refresh_url, state),
    )
    .await
}

async fn rotate_token(
    client: &reqwest::Client,
    refresh_url: &Url,
    state: &RwLock<TokenState>,
) -> Result<(), McpError> {
    let current = state.read().await.token.clone();
    let resp = client
        .post(refresh_url.clone())
        .bearer_auth(current.expose_secret())
        .send()
        .await
        .map_err(|e| McpError::Upstream(e.without_url().to_string()))?;
    gatehouse_trace_context::note_status(resp.status().as_u16());
    if resp.status() == StatusCode::UNAUTHORIZED || resp.status() == StatusCode::FORBIDDEN {
        return Err(McpError::Unauthorized);
    }
    if !resp.status().is_success() {
        return Err(McpError::Upstream(format!(
            "token refresh returned HTTP {}",
            resp.status().as_u16()
        )));
    }
    let rotated: AgentToolTokenRefreshResponse = resp
        .json()
        .await
        .map_err(|e| McpError::Upstream(e.without_url().to_string()))?;
    let mut guard = state.write().await;
    guard.token = SecretString::new(rotated.token);
    guard.issued_at = now_unix();
    guard.expires_at = Some(rotated.expires_at_unix_seconds);
    Ok(())
}

pub(super) async fn decode_rpc(resp: reqwest::Response) -> Result<AgentToolRpcResponse, McpError> {
    if resp.status() == StatusCode::UNAUTHORIZED || resp.status() == StatusCode::FORBIDDEN {
        return Err(McpError::Unauthorized);
    }
    if !resp.status().is_success() {
        return Err(McpError::Upstream(format!(
            "agent-tools RPC returned HTTP {}",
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
        .map_err(|_| McpError::Upstream("invalid agent-tools RPC response".into()))
}

pub(super) fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
