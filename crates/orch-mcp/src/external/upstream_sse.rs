use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use gatehouse_wire::ensure_external_mcp_url_safe;
use http::{HeaderName, HeaderValue, StatusCode, header};
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::sync::{Mutex, oneshot};
use url::Url;

use crate::McpError;
use crate::external::dns::{DnsResolver, IpAllowCheck, build_safe_sse_client};
use crate::external::proxy::ExternalMcpUpstream;
use crate::external::sse_reader::{ActiveSseConnection, PendingMap, spawn_sse_reader};
use crate::external::sse_stream::{BoundedSseBytes, ensure_same_origin_endpoint};
use crate::external::upstream_http::parse_secret_headers;
use crate::protocol::MAX_RESPONSE_BYTES;

const MAX_PENDING_SSE_REQUESTS: usize = 64;

/// Legacy MCP SSE upstream (`GET` SSE stream -> same-origin `event: endpoint` -> `POST` + `event: message`).
pub struct SseUpstream {
    sse_url: Url,
    headers: Vec<(HeaderName, SecretString)>,
    client: reqwest::Client,
    timeout: Duration,
    require_https_ssrf: bool,
    connection: Mutex<Option<ActiveSseConnection>>,
}

impl SseUpstream {
    pub fn new(
        raw_url: &str,
        headers: Vec<(String, SecretString)>,
        timeout: Duration,
        resolver: Arc<dyn DnsResolver>,
    ) -> Result<Self, McpError> {
        Self::new_with_ip_check(raw_url, headers, timeout, resolver, None)
    }

    pub fn new_with_ip_check(
        raw_url: &str,
        headers: Vec<(String, SecretString)>,
        timeout: Duration,
        resolver: Arc<dyn DnsResolver>,
        ip_check: Option<IpAllowCheck>,
    ) -> Result<Self, McpError> {
        let sse_url = ensure_external_mcp_url_safe(raw_url)
            .map_err(|err| McpError::Invalid(format!("unsafe external MCP SSE URL: {err}")))?;
        let client = build_safe_sse_client(timeout, resolver, ip_check)?;
        Self::from_parts(sse_url, headers, client, timeout, true)
    }

    #[cfg(test)]
    pub(crate) fn new_with_client(
        sse_url: Url,
        headers: Vec<(String, SecretString)>,
        client: reqwest::Client,
        timeout: Duration,
        require_https_ssrf: bool,
    ) -> Result<Self, McpError> {
        Self::from_parts(sse_url, headers, client, timeout, require_https_ssrf)
    }

    fn from_parts(
        sse_url: Url,
        headers: Vec<(String, SecretString)>,
        client: reqwest::Client,
        timeout: Duration,
        require_https_ssrf: bool,
    ) -> Result<Self, McpError> {
        Ok(Self {
            sse_url,
            headers: parse_secret_headers(headers)?,
            client,
            timeout,
            require_https_ssrf,
            connection: Mutex::new(None),
        })
    }

    async fn ensure_connected(&self) -> Result<(Url, PendingMap), McpError> {
        let mut guard = self.connection.lock().await;
        if let Some(conn) = guard.as_ref()
            && !conn.reader_task.is_finished()
        {
            return Ok((conn.post_url.clone(), Arc::clone(&conn.pending)));
        }
        guard.take();
        let conn = self.connect_sse().await?;
        let result = (conn.post_url.clone(), Arc::clone(&conn.pending));
        *guard = Some(conn);
        Ok(result)
    }

    async fn connect_sse(&self) -> Result<ActiveSseConnection, McpError> {
        let mut req = self
            .client
            .get(self.sse_url.clone())
            .header(header::ACCEPT, "text/event-stream");
        for (name, secret) in &self.headers {
            let value = HeaderValue::from_str(secret.expose_secret())
                .map_err(|_| McpError::Invalid("invalid MCP header value".into()))?;
            req = req.header(name.clone(), value);
        }
        let resp = tokio::time::timeout(self.timeout, req.send())
            .await
            .map_err(|_| McpError::Upstream("SSE connect timed out".into()))?
            .map_err(|e| McpError::Upstream(format!("SSE connect failed: {}", e.without_url())))?;
        let status = resp.status();
        if status.is_redirection() {
            return Err(McpError::Upstream("SSE upstream attempted redirect".into()));
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(McpError::Unauthorized);
        }
        if !status.is_success() {
            return Err(McpError::Upstream(format!(
                "SSE upstream returned HTTP {}",
                status.as_u16()
            )));
        }
        let handshake_done = Arc::new(AtomicBool::new(false));
        let bounded = BoundedSseBytes::long_lived_sse(
            resp.bytes_stream(),
            MAX_RESPONSE_BYTES,
            Arc::clone(&handshake_done),
        );
        let mut stream = bounded.eventsource();
        let post_url = tokio::time::timeout(self.timeout, async {
            while let Some(item) = stream.next().await {
                let event = match item {
                    Ok(ev) => ev,
                    Err(eventsource_stream::EventStreamError::Transport(
                        McpError::FrameTooLarge,
                    )) => return Err(McpError::FrameTooLarge),
                    Err(err) => {
                        return Err(McpError::Upstream(format!("SSE stream read error: {err}")));
                    }
                };
                if event.event == "endpoint" {
                    return ensure_same_origin_endpoint(
                        &self.sse_url,
                        event.data.trim(),
                        self.require_https_ssrf,
                    );
                }
            }
            Err(McpError::Upstream(
                "SSE stream closed before advertising endpoint".into(),
            ))
        })
        .await
        .map_err(|_| McpError::Upstream("timed out waiting for SSE endpoint event".into()))??;
        handshake_done.store(true, Ordering::Release);
        Ok(spawn_sse_reader(stream, post_url))
    }
}

#[async_trait]
impl ExternalMcpUpstream for SseUpstream {
    async fn forward(&self, request: Value) -> Result<Option<Value>, McpError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::McpRequest,
            async {
                let (post_url, pending) = self.ensure_connected().await?;
                let mut builder = self
                    .client
                    .post(post_url)
                    .header(header::CONTENT_TYPE, "application/json");
                for (name, secret) in &self.headers {
                    let value = HeaderValue::from_str(secret.expose_secret())
                        .map_err(|_| McpError::Invalid("invalid MCP header value".into()))?;
                    builder = builder.header(name.clone(), value);
                }
                let id_key = request
                    .get("id")
                    .and_then(|id| serde_json::to_string(id).ok());
                let rx = if let Some(ref key) = id_key {
                    let mut map = pending.lock().await;
                    if map.contains_key(key) {
                        return Err(McpError::Invalid(
                            "duplicate in-flight SSE JSON-RPC request id".into(),
                        ));
                    }
                    if map.len() >= MAX_PENDING_SSE_REQUESTS {
                        return Err(McpError::Upstream("too many in-flight SSE requests".into()));
                    }
                    let (tx, rx) = oneshot::channel();
                    map.insert(key.clone(), tx);
                    Some(rx)
                } else {
                    None
                };
                let resp =
                    match tokio::time::timeout(self.timeout, builder.json(&request).send()).await {
                        Ok(Ok(resp)) => resp,
                        Ok(Err(e)) => {
                            remove_pending(&pending, id_key.as_deref()).await;
                            return Err(McpError::Upstream(format!("SSE POST failed: {e}")));
                        }
                        Err(_) => {
                            remove_pending(&pending, id_key.as_deref()).await;
                            return Err(McpError::Upstream("SSE POST timed out".into()));
                        }
                    };
                let status = resp.status();
                if status.is_redirection() || !status.is_success() {
                    remove_pending(&pending, id_key.as_deref()).await;
                    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                        return Err(McpError::Unauthorized);
                    }
                    return Err(McpError::Upstream(format!(
                        "SSE POST returned HTTP {}",
                        status.as_u16()
                    )));
                }
                let Some(rx) = rx else {
                    return Ok(None);
                };
                match tokio::time::timeout(self.timeout, rx).await {
                    Ok(Ok(result)) => result.map(Some),
                    Ok(Err(_)) => Err(McpError::Upstream("SSE response channel closed".into())),
                    Err(_) => {
                        remove_pending(&pending, id_key.as_deref()).await;
                        Err(McpError::Upstream("SSE response timed out".into()))
                    }
                }
            },
        )
        .await
    }

    async fn shutdown(&self) {
        self.connection.lock().await.take();
    }
}

async fn remove_pending(pending: &PendingMap, key: Option<&str>) {
    if let Some(key) = key {
        pending.lock().await.remove(key);
    }
}
