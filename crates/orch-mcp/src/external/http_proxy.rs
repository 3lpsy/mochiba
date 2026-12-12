use std::sync::Arc;
use std::time::Duration;

use orch_runtime::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};

use crate::McpError;
use crate::external::dns::{DnsResolver, SystemDnsResolver};
use crate::external::framing::{
    LineStatus, json_rpc_error, read_bounded_line, read_secret_env, trim_line, write_json_line,
};
use crate::external::policy::{McpToolFilter, ensure_single_jsonrpc_request};
use crate::external::proxy::{ExternalMcpProxyConfig, ExternalMcpUpstream, govern_request};
use crate::external::upstream_http::StreamableHttpUpstream;
use crate::external::upstream_sse::SseUpstream;
use crate::protocol::{INVALID_REQUEST, MAX_REQUEST_BYTES, PARSE_ERROR};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpProxyHeaderMapping {
    pub header_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_prefix: Option<String>,
    pub secret_env: String,
}

/// Non-secret config JSON passed via `--config-env <ENV>` to `gatehouse mcp-bridge --http-proxy`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HttpProxyConfig {
    pub server_id: String,
    pub transport: String,
    pub url: String,
    #[serde(default)]
    pub header_map: Vec<HttpProxyHeaderMapping>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    pub timeout_seconds: u32,
}

/// Runs `gatehouse mcp-bridge --http-proxy --config-env <ENV>` for isolated guest/sidecar runtimes.
pub async fn serve_http_proxy_stdio(config_env: &str) -> Result<(), McpError> {
    let raw = std::env::var(config_env)
        .map_err(|_| McpError::Invalid(format!("missing config env {config_env}")))?;
    let config: HttpProxyConfig = serde_json::from_str(&raw)
        .map_err(|e| McpError::Invalid(format!("invalid http proxy config: {e}")))?;
    let timeout = Duration::from_secs(u64::from(config.timeout_seconds.clamp(1, 300)));
    let mut headers = Vec::with_capacity(config.header_map.len());
    for mapping in &config.header_map {
        let secret = read_secret_env(&mapping.secret_env)?;
        let full = match &mapping.value_prefix {
            Some(prefix) => SecretString::new(format!("{prefix}{}", secret.expose_secret())),
            None => secret,
        };
        headers.push((mapping.header_name.clone(), full));
    }
    let resolver: Arc<dyn DnsResolver> = Arc::new(SystemDnsResolver);
    let upstream: Arc<dyn ExternalMcpUpstream> = match config.transport.as_str() {
        "streamable_http" => Arc::new(StreamableHttpUpstream::new(
            &config.url,
            headers,
            timeout,
            resolver,
        )?),
        "sse" => Arc::new(SseUpstream::new(&config.url, headers, timeout, resolver)?),
        other => {
            return Err(McpError::Invalid(format!(
                "unsupported http-proxy transport: {other}"
            )));
        }
    };
    let proxy_config = ExternalMcpProxyConfig {
        session_id: "remote-guest".into(),
        server_id: config.server_id,
        filter: McpToolFilter::from_lists(&config.allowed_tools, &config.denied_tools),
        timeout,
    };
    let result = serve_governed_stdio_io(
        upstream.as_ref(),
        &proxy_config,
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await;
    upstream.shutdown().await;
    result
}

pub(crate) async fn serve_governed_stdio_io<R, W>(
    upstream: &dyn ExternalMcpUpstream,
    config: &ExternalMcpProxyConfig,
    reader: R,
    mut writer: W,
) -> Result<(), McpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        match read_bounded_line(&mut lines, &mut buf, MAX_REQUEST_BYTES + 2).await? {
            LineStatus::Eof => break,
            LineStatus::TooLarge => {
                write_json_line(
                    &mut writer,
                    &json_rpc_error(None, PARSE_ERROR, "request frame too large"),
                )
                .await?;
                continue;
            }
            LineStatus::Ok => {}
        }
        let trimmed = trim_line(&buf);
        if trimmed.is_empty() {
            continue;
        }
        let Ok(request) = serde_json::from_slice::<Value>(trimmed) else {
            write_json_line(
                &mut writer,
                &json_rpc_error(None, PARSE_ERROR, "invalid JSON-RPC 2.0 request"),
            )
            .await?;
            continue;
        };
        if let Err(reason) = ensure_single_jsonrpc_request(&request) {
            let id = request.get("id").cloned();
            write_json_line(&mut writer, &json_rpc_error(id, INVALID_REQUEST, reason)).await?;
            continue;
        }
        if let Some(resp) = govern_request(upstream, config, request).await? {
            write_json_line(&mut writer, &resp).await?;
        }
    }
    Ok(())
}
