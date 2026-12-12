use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use orch_runtime::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout};

use crate::McpError;
use crate::external::framing::{
    LineStatus, json_rpc_error, read_bounded_line, read_secret_env, trim_line, write_json_line,
};
use crate::external::policy::{
    McpToolFilter, ensure_safe_stdio_command, ensure_single_jsonrpc_request,
};
use crate::external::upstream_stdio::{read_matching_child_response, spawn_governed_child};
use crate::protocol::{
    INTERNAL_ERROR, INVALID_PARAMS, INVALID_REQUEST, MAX_REQUEST_BYTES, PARSE_ERROR,
};

/// Non-secret config JSON passed via `--config-env <ENV>` to `gatehouse mcp-bridge --stdio-proxy`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StdioProxyConfig {
    pub server_id: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// Maps target `env_name` (e.g. `GITHUB_TOKEN`) to source secret env var.
    #[serde(default)]
    pub env_map: BTreeMap<String, String>,
    #[serde(default)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub denied_tools: Vec<String>,
    pub timeout_seconds: u32,
}

/// Runs `gatehouse mcp-bridge --stdio-proxy --config-env <ENV>` governing an allowlisted child subprocess.
pub async fn serve_stdio_proxy(config_env: &str) -> Result<(), McpError> {
    let raw = std::env::var(config_env)
        .map_err(|_| McpError::Invalid(format!("missing config env {config_env}")))?;
    let config: StdioProxyConfig = serde_json::from_str(&raw)
        .map_err(|e| McpError::Invalid(format!("invalid stdio proxy config: {e}")))?;
    let mut resolved_env = BTreeMap::new();
    for (target_env, source_env) in &config.env_map {
        if !gatehouse_wire::is_valid_portable_env_name(target_env)
            || gatehouse_wire::is_reserved_mcp_env_name(target_env)
        {
            return Err(McpError::Invalid(format!(
                "disallowed target env var {target_env}"
            )));
        }
        resolved_env.insert(target_env.clone(), read_secret_env(source_env)?);
    }
    serve_stdio_proxy_io(
        config,
        resolved_env,
        tokio::io::stdin(),
        tokio::io::stdout(),
    )
    .await
}

pub(crate) async fn serve_stdio_proxy_io<R, W>(
    config: StdioProxyConfig,
    resolved_env: BTreeMap<String, SecretString>,
    reader: R,
    mut writer: W,
) -> Result<(), McpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    ensure_safe_stdio_command(&config.command, &config.args)?;
    let timeout = Duration::from_secs(u64::from(config.timeout_seconds.clamp(1, 300)));
    let filter = McpToolFilter::from_lists(&config.allowed_tools, &config.denied_tools);
    let mut child = spawn_governed_child(&config.command, &config.args, &resolved_env, None)?;
    let mut child_stdin = child
        .stdin
        .take()
        .ok_or_else(|| McpError::Upstream("child stdin unavailable".into()))?;
    let child_stdout = child
        .stdout
        .take()
        .ok_or_else(|| McpError::Upstream("child stdout unavailable".into()))?;
    let mut child_reader = BufReader::new(child_stdout);
    let mut child_buf = Vec::new();
    let mut parent_reader = BufReader::new(reader);
    let mut parent_buf = Vec::new();

    loop {
        match read_bounded_line(&mut parent_reader, &mut parent_buf, MAX_REQUEST_BYTES + 2).await? {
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
        let trimmed = trim_line(&parent_buf);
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
        forward_stdio_request(
            &config.server_id,
            &filter,
            timeout,
            request,
            &mut child_stdin,
            &mut child_reader,
            &mut child_buf,
            &mut writer,
        )
        .await?;
    }
    drop(child_stdin);
    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    let _ = child.kill().await;
    let _ = child.wait().await;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn forward_stdio_request<W: AsyncWrite + Unpin>(
    server_id: &str,
    filter: &McpToolFilter,
    timeout: Duration,
    request: Value,
    child_stdin: &mut ChildStdin,
    child_reader: &mut BufReader<ChildStdout>,
    child_buf: &mut Vec<u8>,
    writer: &mut W,
) -> Result<(), McpError> {
    let method = match ensure_single_jsonrpc_request(&request) {
        Ok(method) => method.to_owned(),
        Err(reason) => {
            let id = request.get("id").cloned();
            return write_json_line(writer, &json_rpc_error(id, INVALID_REQUEST, reason)).await;
        }
    };
    let id = request.get("id").cloned();
    let started = Instant::now();
    let tool_name = match filter.ensure_tool_call_allowed(&request) {
        Ok(name) => name,
        Err(reason) => {
            tracing::info!(
                mcp_server_id = %server_id,
                method = %method,
                outcome = "denied",
                latency_ms = started.elapsed().as_millis(),
                "stdio external MCP tool call denied"
            );
            return write_json_line(writer, &json_rpc_error(id, INVALID_PARAMS, &reason)).await;
        }
    };
    let mut wire = serde_json::to_vec(&request)
        .map_err(|e| McpError::Invalid(format!("encode stdio request: {e}")))?;
    wire.push(b'\n');
    child_stdin
        .write_all(&wire)
        .await
        .map_err(|e| McpError::io("write stdio MCP child stdin", e))?;
    child_stdin
        .flush()
        .await
        .map_err(|e| McpError::io("flush stdio MCP child stdin", e))?;
    if id.is_none() {
        return Ok(());
    }
    match tokio::time::timeout(
        timeout,
        read_matching_child_response(child_reader, child_buf, id.as_ref()),
    )
    .await
    {
        Ok(Ok(mut resp)) => {
            if method == "tools/list" {
                filter.filter_tools_list_response(&mut resp);
            }
            tracing::info!(
                mcp_server_id = %server_id,
                method = %method,
                tool_name = tool_name.as_deref().unwrap_or(""),
                outcome = "ok",
                latency_ms = started.elapsed().as_millis(),
                "stdio external MCP request completed"
            );
            write_json_line(writer, &resp).await
        }
        Ok(Err(err)) => {
            write_json_line(
                writer,
                &json_rpc_error(id, INTERNAL_ERROR, &err.to_string()),
            )
            .await
        }
        Err(_) => {
            tracing::info!(
                mcp_server_id = %server_id,
                method = %method,
                tool_name = tool_name.as_deref().unwrap_or(""),
                outcome = "timeout",
                latency_ms = started.elapsed().as_millis(),
                "stdio external MCP request timed out"
            );
            write_json_line(
                writer,
                &json_rpc_error(id, INTERNAL_ERROR, "external MCP request timed out"),
            )
            .await
        }
    }
}
