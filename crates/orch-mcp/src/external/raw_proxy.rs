use std::path::PathBuf;
use std::time::Duration;

use bytes::Bytes;
use http::{Method, Request, StatusCode, header};
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::UnixStream;
use url::Url;

use crate::McpError;
use crate::external::framing::{
    LineStatus, json_rpc_error, read_bounded_line, read_secret_env, trim_line, write_json_line,
};
use crate::external::policy::ensure_single_jsonrpc_request;
use crate::protocol::{
    INTERNAL_ERROR, INVALID_REQUEST, MAX_REQUEST_BYTES, MAX_RESPONSE_BYTES, PARSE_ERROR,
};

const RAW_PROXY_TIMEOUT: Duration = Duration::from_secs(315);

#[derive(Debug, Clone)]
pub struct RawProxyConfig {
    pub socket: Option<PathBuf>,
    pub upstream_env: Option<String>,
    pub token_env: String,
}

/// Runs a generic newline-delimited JSON-RPC stdio shim forwarding frames over UDS or loopback HTTP.
pub async fn serve_raw_proxy_stdio(config: RawProxyConfig) -> Result<(), McpError> {
    let token = read_secret_env(&config.token_env)?;
    let target = resolve_target(&config)?;
    serve_raw_proxy_io(target, token, tokio::io::stdin(), tokio::io::stdout()).await
}

pub(crate) enum RawProxyTarget {
    Uds(PathBuf),
    LoopbackHttp(Url, reqwest::Client),
}

fn resolve_target(config: &RawProxyConfig) -> Result<RawProxyTarget, McpError> {
    if let Some(socket) = &config.socket {
        return Ok(RawProxyTarget::Uds(socket.clone()));
    }
    let env_name = config
        .upstream_env
        .as_deref()
        .ok_or_else(|| McpError::Invalid("missing --socket or --upstream-env".into()))?;
    let raw = std::env::var(env_name)
        .map_err(|_| McpError::Invalid(format!("missing upstream env {env_name}")))?;
    let url = Url::parse(raw.trim())
        .map_err(|e| McpError::Invalid(format!("invalid loopback upstream URL: {e}")))?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"))
    {
        return Err(McpError::Invalid(
            "raw-proxy HTTP upstream must be loopback http://".into(),
        ));
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(RAW_PROXY_TIMEOUT)
        .build()
        .map_err(|e| McpError::Upstream(e.to_string()))?;
    Ok(RawProxyTarget::LoopbackHttp(url, client))
}

pub(crate) async fn serve_raw_proxy_io<R, W>(
    target: RawProxyTarget,
    token: SecretString,
    reader: R,
    mut writer: W,
) -> Result<(), McpError>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut lines = BufReader::new(reader);
    let mut buf = Vec::new();
    let max_line = MAX_REQUEST_BYTES + 2;
    loop {
        match read_bounded_line(&mut lines, &mut buf, max_line).await? {
            LineStatus::Eof => break,
            LineStatus::TooLarge => {
                let err = json_rpc_error(None, PARSE_ERROR, "request frame too large");
                write_json_line(&mut writer, &err).await?;
                continue;
            }
            LineStatus::Ok => {}
        }
        let trimmed = trim_line(&buf);
        if trimmed.is_empty() {
            continue;
        }
        let Ok(parsed) = serde_json::from_slice::<Value>(trimmed) else {
            let err = json_rpc_error(None, PARSE_ERROR, "invalid JSON-RPC 2.0 request");
            write_json_line(&mut writer, &err).await?;
            continue;
        };
        let id = parsed.get("id").cloned();
        if let Err(reason) = ensure_single_jsonrpc_request(&parsed) {
            write_json_line(&mut writer, &json_rpc_error(id, INVALID_REQUEST, reason)).await?;
            continue;
        }
        let body = Bytes::copy_from_slice(trimmed);
        match forward_raw(&target, &token, body).await {
            Ok(Some(bytes)) => {
                let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
                    McpError::Upstream("invalid JSON-RPC response from proxy".into())
                })?;
                write_json_line(&mut writer, &value).await?;
            }
            Ok(None) => {}
            Err(err) => {
                if id.is_some() {
                    let resp = json_rpc_error(id, INTERNAL_ERROR, &err.to_string());
                    write_json_line(&mut writer, &resp).await?;
                }
            }
        }
    }
    Ok(())
}

async fn forward_raw(
    target: &RawProxyTarget,
    token: &SecretString,
    body: Bytes,
) -> Result<Option<Vec<u8>>, McpError> {
    match target {
        RawProxyTarget::Uds(path) => post_uds(path, token, body).await,
        RawProxyTarget::LoopbackHttp(url, client) => post_http(url, client, token, body).await,
    }
}

async fn post_uds(
    socket_path: &PathBuf,
    token: &SecretString,
    body: Bytes,
) -> Result<Option<Vec<u8>>, McpError> {
    let stream = UnixStream::connect(socket_path)
        .await
        .map_err(|e| McpError::io("connect external MCP UDS socket", e))?;
    let (mut sender, conn) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| McpError::Upstream(format!("UDS HTTP handshake failed: {e}")))?;
    let conn_task = tokio::spawn(async move {
        let _ = conn.await;
    });
    let req = Request::builder()
        .method(Method::POST)
        .uri("/mcp")
        .header(header::HOST, "localhost")
        .header(header::CONTENT_TYPE, "application/json")
        .header(
            header::AUTHORIZATION,
            format!("Bearer {}", token.expose_secret()),
        )
        .body(Full::new(body))
        .map_err(|e| McpError::Invalid(e.to_string()))?;
    let resp = tokio::time::timeout(RAW_PROXY_TIMEOUT, sender.send_request(req))
        .await
        .map_err(|_| McpError::Upstream("UDS MCP proxy timed out".into()))?
        .map_err(|e| McpError::Upstream(format!("UDS request failed: {e}")))?;
    let status = resp.status();
    let bytes = read_bounded_hyper(resp.into_body()).await;
    conn_task.abort();
    let bytes = bytes?;
    if status == StatusCode::ACCEPTED || status == StatusCode::NO_CONTENT || bytes.is_empty() {
        return Ok(None);
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(McpError::Unauthorized);
    }
    if !status.is_success() {
        return Err(McpError::Upstream(format!(
            "proxy returned HTTP {}",
            status.as_u16()
        )));
    }
    Ok(Some(bytes))
}

async fn post_http(
    url: &Url,
    client: &reqwest::Client,
    token: &SecretString,
    body: Bytes,
) -> Result<Option<Vec<u8>>, McpError> {
    let resp = client
        .post(url.clone())
        .header(header::CONTENT_TYPE, "application/json")
        .bearer_auth(token.expose_secret())
        .body(body)
        .send()
        .await
        .map_err(|e| McpError::Upstream(e.without_url().to_string()))?;
    let status = resp.status();
    if status == StatusCode::ACCEPTED || status == StatusCode::NO_CONTENT {
        return Ok(None);
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Err(McpError::Unauthorized);
    }
    if !status.is_success() {
        return Err(McpError::Upstream(format!(
            "proxy returned HTTP {}",
            status.as_u16()
        )));
    }
    let bytes = crate::external::upstream_http::read_bounded_reqwest(resp).await?;
    if bytes.is_empty() {
        Ok(None)
    } else {
        Ok(Some(bytes))
    }
}

async fn read_bounded_hyper(mut body: hyper::body::Incoming) -> Result<Vec<u8>, McpError> {
    let mut output = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|e| McpError::Upstream(format!("UDS read error: {e}")))?;
        if let Some(chunk) = frame.data_ref() {
            if output.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
                return Err(McpError::FrameTooLarge);
            }
            output.extend_from_slice(chunk);
        }
    }
    Ok(output)
}
