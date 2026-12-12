use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use gatehouse_wire::ensure_external_mcp_url_safe;
use http::{HeaderName, HeaderValue, StatusCode, header};
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::sync::Mutex;
use url::Url;

use crate::McpError;
use crate::external::dns::{DnsResolver, IpAllowCheck, build_safe_http_client_with_ip_check};
use crate::external::proxy::ExternalMcpUpstream;
use crate::external::sse_stream::BoundedSseBytes;
use crate::protocol::MAX_RESPONSE_BYTES;

const MCP_SESSION_ID_HEADER: &str = "mcp-session-id";
const MAX_SESSION_ID_BYTES: usize = 256;

/// Streamable HTTP upstream supporting JSON and bounded SSE responses plus `Mcp-Session-Id`.
pub struct StreamableHttpUpstream {
    url: Url,
    headers: Vec<(HeaderName, SecretString)>,
    client: reqwest::Client,
    timeout: Duration,
    session_id: Mutex<Option<String>>,
}

impl StreamableHttpUpstream {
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
        let url = ensure_external_mcp_url_safe(raw_url)
            .map_err(|err| McpError::Invalid(format!("unsafe external MCP URL: {err}")))?;
        let client = build_safe_http_client_with_ip_check(timeout, resolver, ip_check)?;
        Self::from_parts(url, headers, client, timeout)
    }

    #[cfg(test)]
    pub(crate) fn new_with_client(
        url: Url,
        headers: Vec<(String, SecretString)>,
        client: reqwest::Client,
        timeout: Duration,
    ) -> Result<Self, McpError> {
        Self::from_parts(url, headers, client, timeout)
    }

    fn from_parts(
        url: Url,
        headers: Vec<(String, SecretString)>,
        client: reqwest::Client,
        timeout: Duration,
    ) -> Result<Self, McpError> {
        let parsed_headers = parse_secret_headers(headers)?;
        Ok(Self {
            url,
            headers: parsed_headers,
            client,
            timeout,
            session_id: Mutex::new(None),
        })
    }

    async fn read_sse_response(
        &self,
        resp: reqwest::Response,
        expected_id: Option<&Value>,
    ) -> Result<Option<Value>, McpError> {
        let bounded = BoundedSseBytes::bounded_response(resp.bytes_stream(), MAX_RESPONSE_BYTES);
        let mut stream = bounded.eventsource();
        while let Some(item) = stream.next().await {
            let event = match item {
                Ok(ev) => ev,
                Err(eventsource_stream::EventStreamError::Transport(McpError::FrameTooLarge)) => {
                    return Err(McpError::FrameTooLarge);
                }
                Err(err) => return Err(McpError::Upstream(format!("SSE stream error: {err}"))),
            };
            let trimmed = event.data.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
                continue;
            };
            let is_response = value.get("result").is_some() || value.get("error").is_some();
            if !is_response {
                continue;
            }
            if expected_id.is_none() || value.get("id") == expected_id {
                return Ok(Some(value));
            }
        }
        if expected_id.is_none() {
            Ok(None)
        } else {
            Err(McpError::Upstream(
                "SSE response ended without matching JSON-RPC result".into(),
            ))
        }
    }
}

#[async_trait]
impl ExternalMcpUpstream for StreamableHttpUpstream {
    async fn forward(&self, request: Value) -> Result<Option<Value>, McpError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::McpRequest,
            async {
                let expected_id = request.get("id").cloned();
                let mut builder = self
                    .client
                    .post(self.url.clone())
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::ACCEPT, "application/json, text/event-stream");
                for (name, secret) in &self.headers {
                    let value = HeaderValue::from_str(secret.expose_secret())
                        .map_err(|_| McpError::Invalid("invalid MCP header value".into()))?;
                    builder = builder.header(name.clone(), value);
                }
                if let Some(session_id) = self.session_id.lock().await.clone() {
                    builder = builder.header(MCP_SESSION_ID_HEADER, session_id);
                }
                let resp = tokio::time::timeout(self.timeout, builder.json(&request).send())
                    .await
                    .map_err(|_| McpError::Upstream("external MCP HTTP request timed out".into()))?
                    .map_err(|e| {
                        McpError::Upstream(format!(
                            "external MCP HTTP request failed: {}",
                            e.without_url()
                        ))
                    })?;
                let status = resp.status();
                if status.is_redirection() {
                    return Err(McpError::Upstream(
                        "external MCP server attempted an HTTP redirect".into(),
                    ));
                }
                if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
                    return Err(McpError::Unauthorized);
                }
                if let Some(sid) = resp
                    .headers()
                    .get(MCP_SESSION_ID_HEADER)
                    .and_then(|v| v.to_str().ok())
                    && !sid.is_empty()
                    && sid.len() <= MAX_SESSION_ID_BYTES
                    && !sid.chars().any(char::is_control)
                {
                    *self.session_id.lock().await = Some(sid.to_owned());
                }
                if status == StatusCode::ACCEPTED || status == StatusCode::NO_CONTENT {
                    return Ok(None);
                }
                if !status.is_success() {
                    return Err(McpError::Upstream(format!(
                        "external MCP server returned HTTP {}",
                        status.as_u16()
                    )));
                }
                let content_type = resp
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if content_type.starts_with("text/event-stream") {
                    return tokio::time::timeout(
                        self.timeout,
                        self.read_sse_response(resp, expected_id.as_ref()),
                    )
                    .await
                    .map_err(|_| {
                        McpError::Upstream("external MCP SSE response timed out".into())
                    })?;
                }
                let bytes = tokio::time::timeout(self.timeout, read_bounded_reqwest(resp))
                    .await
                    .map_err(|_| {
                        McpError::Upstream("external MCP response body timed out".into())
                    })??;
                if bytes.is_empty() {
                    return Ok(None);
                }
                let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
                    McpError::Upstream("invalid JSON-RPC response from external MCP".into())
                })?;
                Ok(Some(value))
            },
        )
        .await
    }
}

pub(crate) fn parse_secret_headers(
    headers: Vec<(String, SecretString)>,
) -> Result<Vec<(HeaderName, SecretString)>, McpError> {
    let mut out = Vec::with_capacity(headers.len());
    for (name, value) in headers {
        if !gatehouse_wire::is_valid_mcp_header_name(&name) {
            return Err(McpError::Invalid(format!(
                "invalid MCP header name: {name}"
            )));
        }
        let header_name = HeaderName::from_bytes(name.as_bytes())
            .map_err(|_| McpError::Invalid(format!("invalid HTTP header name: {name}")))?;
        if value.expose_secret().chars().any(char::is_control) {
            return Err(McpError::Invalid(
                "MCP header value contains control characters".into(),
            ));
        }
        out.push((header_name, value));
    }
    Ok(out)
}

pub(crate) async fn read_bounded_reqwest(mut resp: reqwest::Response) -> Result<Vec<u8>, McpError> {
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| {
        McpError::Upstream(format!(
            "error reading external MCP response: {}",
            e.without_url()
        ))
    })? {
        if out.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(McpError::FrameTooLarge);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}
