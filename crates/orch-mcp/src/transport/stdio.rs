use std::path::{Path, PathBuf};
use std::sync::Arc;

use orch_runtime::SecretString;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use url::Url;

use crate::McpError;
use crate::protocol::{
    JsonRpcResponse, MAX_REQUEST_BYTES, PARSE_ERROR, handle_jsonrpc_message, parse_request,
};
use crate::upstream::{AgentToolUpstream, DirectGatehouseUpstream, TcpMcpUpstream, UdsUpstream};

#[derive(Debug, Default, Clone)]
pub struct StdioBridgeConfig {
    pub endpoint: Option<String>,
    pub socket: Option<PathBuf>,
    pub ca_file: Option<PathBuf>,
    pub token_file: Option<PathBuf>,
}

/// Runs the newline-delimited JSON-RPC MCP server over `stdin`/`stdout` (logs to stderr only).
pub async fn serve_stdio(config: StdioBridgeConfig) -> Result<(), McpError> {
    let upstream = build_upstream_from_config(config)?;
    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();
    serve_stdio_io(upstream.as_ref(), stdin, stdout).await
}

pub(crate) async fn serve_stdio_io<R, W>(
    upstream: &dyn AgentToolUpstream,
    reader: R,
    mut writer: W,
) -> Result<(), McpError>
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reader);
    let mut buf = Vec::new();
    let max_line = MAX_REQUEST_BYTES + 2;
    loop {
        match read_bounded_line(&mut lines, &mut buf, max_line).await? {
            LineStatus::Eof => break,
            LineStatus::TooLarge => {
                let err = JsonRpcResponse::err(None, PARSE_ERROR, "request frame too large");
                write_line(&mut writer, &err).await?;
                continue;
            }
            LineStatus::Ok => {}
        }
        let trimmed = trim_line(&buf);
        if trimmed.is_empty() {
            continue;
        }
        let response = match parse_request(trimmed) {
            Ok(req) => handle_jsonrpc_message(upstream, req).await,
            Err(_) => Some(JsonRpcResponse::err(
                None,
                PARSE_ERROR,
                "invalid JSON-RPC 2.0 request",
            )),
        };
        if let Some(resp) = response {
            write_line(&mut writer, &resp).await?;
        }
    }
    Ok(())
}

enum LineStatus {
    Ok,
    TooLarge,
    Eof,
}

/// Reads one newline-terminated line while bounding memory to `max_bytes` even without newlines.
async fn read_bounded_line<R: tokio::io::AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> Result<LineStatus, McpError> {
    buf.clear();
    let mut saw_any = false;
    let mut exceeded = false;
    loop {
        let available = reader
            .fill_buf()
            .await
            .map_err(|e| McpError::io("read MCP stdin", e))?;
        if available.is_empty() {
            if !saw_any {
                return Ok(LineStatus::Eof);
            }
            return Ok(if exceeded {
                LineStatus::TooLarge
            } else {
                LineStatus::Ok
            });
        }
        saw_any = true;
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let take_len = newline_pos.map_or(available.len(), |pos| pos + 1);
        if !exceeded {
            if buf.len().saturating_add(take_len) > max_bytes {
                exceeded = true;
                buf.clear();
            } else {
                buf.extend_from_slice(&available[..take_len]);
            }
        }
        reader.consume(take_len);
        if newline_pos.is_some() {
            return Ok(if exceeded {
                LineStatus::TooLarge
            } else {
                LineStatus::Ok
            });
        }
    }
}

async fn write_line<W: tokio::io::AsyncWrite + Unpin>(
    writer: &mut W,
    response: &JsonRpcResponse,
) -> Result<(), McpError> {
    let mut encoded = serde_json::to_vec(response)
        .map_err(|e| McpError::Invalid(format!("response encode error: {e}")))?;
    encoded.push(b'\n');
    writer
        .write_all(&encoded)
        .await
        .map_err(|e| McpError::io("write MCP stdout", e))?;
    writer
        .flush()
        .await
        .map_err(|e| McpError::io("flush MCP stdout", e))
}

fn trim_line(bytes: &[u8]) -> &[u8] {
    let mut slice = bytes;
    while slice.last().is_some_and(u8::is_ascii_whitespace) {
        slice = &slice[..slice.len() - 1];
    }
    while slice.first().is_some_and(u8::is_ascii_whitespace) {
        slice = &slice[1..];
    }
    slice
}

fn build_upstream_from_config(
    config: StdioBridgeConfig,
) -> Result<Arc<dyn AgentToolUpstream>, McpError> {
    let token = load_token(config.token_file.as_deref())?;
    let socket = config
        .socket
        .or_else(|| std::env::var_os("MOCHIBA_MCP_SOCKET").map(PathBuf::from));
    if let Some(socket_path) = socket {
        return Ok(Arc::new(UdsUpstream::new(socket_path, token)));
    }
    if let Ok(local_upstream) = std::env::var("MOCHIBA_MCP_UPSTREAM")
        && !local_upstream.trim().is_empty()
    {
        let url = Url::parse(local_upstream.trim())
            .map_err(|e| McpError::Invalid(format!("invalid MOCHIBA_MCP_UPSTREAM: {e}")))?;
        return Ok(Arc::new(TcpMcpUpstream::new(url, token)?));
    }
    let endpoint = config
        .endpoint
        .or_else(|| std::env::var("MOCHIBA_MCP_ENDPOINT").ok())
        .ok_or_else(|| {
            McpError::Invalid(
                "missing MOCHIBA_MCP_SOCKET, MOCHIBA_MCP_UPSTREAM, or MOCHIBA_MCP_ENDPOINT".into(),
            )
        })?;
    let url = Url::parse(endpoint.trim())
        .map_err(|e| McpError::Invalid(format!("invalid MCP endpoint: {e}")))?;
    let ca_file = config
        .ca_file
        .or_else(|| std::env::var_os("MOCHIBA_MCP_CA_FILE").map(PathBuf::from));
    let ca_pem_b64 = std::env::var("MOCHIBA_MCP_CA_PEM_B64").ok();
    let expires_at = std::env::var("MOCHIBA_MCP_TOKEN_EXPIRES_AT")
        .ok()
        .and_then(|raw| raw.trim().parse::<u64>().ok())
        .filter(|&ts| ts > 0);
    Ok(Arc::new(DirectGatehouseUpstream::new_with_ca_pem(
        &url,
        token,
        ca_file.as_deref(),
        ca_pem_b64.as_deref(),
        expires_at,
    )?))
}

fn load_token(token_file: Option<&Path>) -> Result<SecretString, McpError> {
    if let Some(path) = token_file {
        return read_mode_0600_token(path);
    }
    let raw = std::env::var("MOCHIBA_MCP_TOKEN").map_err(|_| McpError::Unauthorized)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.contains('\0') {
        return Err(McpError::Unauthorized);
    }
    Ok(SecretString::new(trimmed.to_owned()))
}

fn read_mode_0600_token(path: &Path) -> Result<SecretString, McpError> {
    let meta = std::fs::symlink_metadata(path).map_err(|e| McpError::io("stat token file", e))?;
    if !meta.file_type().is_file() {
        return Err(McpError::Invalid(
            "token file must be a regular file".into(),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(McpError::Invalid(
                "token file must not be group- or world-accessible (mode 0600 required)".into(),
            ));
        }
    }
    let text = std::fs::read_to_string(path).map_err(|e| McpError::io("read token file", e))?;
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 256 || trimmed.contains('\0') {
        return Err(McpError::Unauthorized);
    }
    Ok(SecretString::new(trimmed.to_owned()))
}
