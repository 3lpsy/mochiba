use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::SecretString;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::McpError;
use crate::external::framing::{LineStatus, read_bounded_line, trim_line};
use crate::external::policy::ensure_safe_stdio_command;
use crate::external::proxy::ExternalMcpUpstream;
use crate::protocol::MAX_RESPONSE_BYTES;

const SAFE_STDIO_HOST_ENV_KEYS: [&str; 5] = ["PATH", "HOME", "TMPDIR", "LANG", "TERM"];

/// Spawns an allowlisted stdio MCP subprocess with a cleared environment containing only safe runtime vars and bound secrets.
pub(crate) fn spawn_governed_child(
    command: &str,
    args: &[String],
    resolved_env: &BTreeMap<String, SecretString>,
    cwd: Option<&Path>,
) -> Result<Child, McpError> {
    let mut cmd = Command::new(command);
    cmd.args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .env_clear();
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    for key in SAFE_STDIO_HOST_ENV_KEYS {
        if let Ok(value) = std::env::var(key) {
            cmd.env(key, value);
        }
    }
    for (target, secret) in resolved_env {
        cmd.env(target, secret.expose_secret());
    }
    cmd.spawn()
        .map_err(|e| McpError::io("spawn stdio external MCP server", e))
}

struct ActiveStdioChild {
    child: Child,
    stdin: ChildStdin,
    reader: BufReader<ChildStdout>,
    buf: Vec<u8>,
}

/// Host-side governed stdio MCP upstream so Vault env secrets stay strictly outside the harness environment.
pub struct StdioUpstream {
    command: String,
    args: Vec<String>,
    resolved_env: BTreeMap<String, SecretString>,
    cwd: Option<PathBuf>,
    state: Mutex<Option<ActiveStdioChild>>,
}

impl StdioUpstream {
    pub fn new(
        command: String,
        args: Vec<String>,
        resolved_env: BTreeMap<String, SecretString>,
        cwd: Option<PathBuf>,
    ) -> Result<Self, McpError> {
        ensure_safe_stdio_command(&command, &args)?;
        for target in resolved_env.keys() {
            if !gatehouse_wire::is_valid_portable_env_name(target)
                || gatehouse_wire::is_reserved_mcp_env_name(target)
            {
                return Err(McpError::Invalid(format!(
                    "disallowed stdio MCP target env var {target}"
                )));
            }
        }
        Ok(Self {
            command,
            args,
            resolved_env,
            cwd,
            state: Mutex::new(None),
        })
    }

    fn spawn_active(&self) -> Result<ActiveStdioChild, McpError> {
        let mut child = spawn_governed_child(
            &self.command,
            &self.args,
            &self.resolved_env,
            self.cwd.as_deref(),
        )?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| McpError::Upstream("stdio MCP child stdin unavailable".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| McpError::Upstream("stdio MCP child stdout unavailable".into()))?;
        Ok(ActiveStdioChild {
            child,
            stdin,
            reader: BufReader::new(stdout),
            buf: Vec::new(),
        })
    }
}

#[async_trait]
impl ExternalMcpUpstream for StdioUpstream {
    async fn forward(&self, request: Value) -> Result<Option<Value>, McpError> {
        let id = request.get("id").cloned();
        let mut wire = serde_json::to_vec(&request)
            .map_err(|e| McpError::Invalid(format!("encode stdio MCP request: {e}")))?;
        wire.push(b'\n');

        let mut guard = self.state.lock().await;
        if let Some(active) = guard.as_mut()
            && active.child.try_wait().ok().flatten().is_some()
        {
            *guard = None;
        }
        if guard.is_none() {
            *guard = Some(self.spawn_active()?);
        }
        let active = guard
            .as_mut()
            .ok_or_else(|| McpError::Upstream("stdio MCP child unavailable".into()))?;
        if let Err(err) = active.stdin.write_all(&wire).await {
            *guard = None;
            return Err(McpError::io("write stdio MCP child stdin", err));
        }
        if let Err(err) = active.stdin.flush().await {
            *guard = None;
            return Err(McpError::io("flush stdio MCP child stdin", err));
        }
        if id.is_none() {
            return Ok(None);
        }
        match read_matching_child_response(&mut active.reader, &mut active.buf, id.as_ref()).await {
            Ok(resp) => Ok(Some(resp)),
            Err(err) => {
                *guard = None;
                Err(err)
            }
        }
    }

    async fn shutdown(&self) {
        if let Some(mut active) = self.state.lock().await.take() {
            drop(active.stdin);
            let _ = tokio::time::timeout(Duration::from_secs(2), active.child.wait()).await;
            let _ = active.child.kill().await;
            let _ = active.child.wait().await;
        }
    }
}

pub(crate) async fn read_matching_child_response<R: AsyncRead + Unpin>(
    reader: &mut BufReader<R>,
    buf: &mut Vec<u8>,
    expected_id: Option<&Value>,
) -> Result<Value, McpError> {
    loop {
        match read_bounded_line(reader, buf, MAX_RESPONSE_BYTES + 2).await? {
            LineStatus::Eof => {
                return Err(McpError::Upstream(
                    "stdio MCP child closed stdout unexpectedly".into(),
                ));
            }
            LineStatus::TooLarge => return Err(McpError::FrameTooLarge),
            LineStatus::Ok => {}
        }
        let trimmed = trim_line(buf);
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(trimmed) else {
            continue;
        };
        let is_response = value.get("result").is_some() || value.get("error").is_some();
        if is_response && (expected_id.is_none() || value.get("id") == expected_id) {
            return Ok(value);
        }
    }
}
