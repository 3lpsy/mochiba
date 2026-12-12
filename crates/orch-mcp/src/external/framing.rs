use orch_runtime::SecretString;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader};

use crate::McpError;

pub(crate) enum LineStatus {
    Ok,
    TooLarge,
    Eof,
}

pub(crate) async fn read_bounded_line<R: AsyncRead + Unpin>(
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
            .map_err(|e| McpError::io("read MCP line", e))?;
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

pub(crate) async fn write_json_line<W: AsyncWrite + Unpin>(
    writer: &mut W,
    value: &Value,
) -> Result<(), McpError> {
    let mut encoded = serde_json::to_vec(value)
        .map_err(|e| McpError::Invalid(format!("JSON-RPC encode error: {e}")))?;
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

pub(crate) fn trim_line(bytes: &[u8]) -> &[u8] {
    let mut slice = bytes;
    while slice.last().is_some_and(u8::is_ascii_whitespace) {
        slice = &slice[..slice.len() - 1];
    }
    while slice.first().is_some_and(u8::is_ascii_whitespace) {
        slice = &slice[1..];
    }
    slice
}

pub(crate) fn read_secret_env(name: &str) -> Result<SecretString, McpError> {
    let raw = std::env::var(name).map_err(|_| McpError::Unauthorized)?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return Err(McpError::Unauthorized);
    }
    Ok(SecretString::new(trimmed.to_owned()))
}

pub(crate) fn json_rpc_error(id: Option<Value>, code: i64, message: &str) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("jsonrpc".into(), json!("2.0"));
    if let Some(id) = id {
        obj.insert("id".into(), id);
    }
    obj.insert("error".into(), json!({ "code": code, "message": message }));
    Value::Object(obj)
}
