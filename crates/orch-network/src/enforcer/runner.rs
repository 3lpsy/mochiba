use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::RuntimeError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_OUTPUT_BYTES: usize = 65_536;

/// Bounded captured output from a firewall CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirewallCommandOutput {
    pub status_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub is_success: bool,
}

/// Mockable command runner for host firewall tools (`nft`, `iptables`, `ip6tables`).
#[async_trait]
pub trait FirewallCommandRunner: Send + Sync {
    async fn run(
        &self,
        program: &Path,
        args: &[String],
        stdin_bytes: Option<&[u8]>,
    ) -> Result<FirewallCommandOutput, RuntimeError>;
}

/// Production command runner using `env_clear()`, `LC_ALL=C`, 5s timeout, and 64 KiB output cap.
#[derive(Debug, Default)]
pub struct SystemFirewallCommandRunner;

#[async_trait]
impl FirewallCommandRunner for SystemFirewallCommandRunner {
    async fn run(
        &self,
        program: &Path,
        args: &[String],
        stdin_bytes: Option<&[u8]>,
    ) -> Result<FirewallCommandOutput, RuntimeError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .env_clear()
            .env("LC_ALL", "C")
            .env("PATH", "/usr/sbin:/sbin:/usr/bin:/bin")
            .stdin(if stdin_bytes.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = command
            .spawn()
            .map_err(|error| RuntimeError::io("spawn firewall command", error))?;
        if let Some(bytes) = stdin_bytes
            && let Some(mut stdin) = child.stdin.take()
        {
            tokio::time::timeout(COMMAND_TIMEOUT, async {
                stdin.write_all(bytes).await?;
                stdin.shutdown().await
            })
            .await
            .map_err(|_| RuntimeError::Backend("firewall command stdin timed out".into()))?
            .map_err(|error| RuntimeError::io("write firewall stdin", error))?;
        }
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let run_future = async {
            let (out, err, status) =
                tokio::join!(read_bounded(stdout), read_bounded(stderr), child.wait());
            let status =
                status.map_err(|error| RuntimeError::io("wait firewall command", error))?;
            Ok::<FirewallCommandOutput, RuntimeError>(FirewallCommandOutput {
                status_code: status.code(),
                stdout: out?,
                stderr: err?,
                is_success: status.success(),
            })
        };
        tokio::time::timeout(COMMAND_TIMEOUT, run_future)
            .await
            .map_err(|_| RuntimeError::Backend("firewall command timed out".into()))?
    }
}

async fn read_bounded<R: AsyncRead + Unpin>(reader: Option<R>) -> Result<String, RuntimeError> {
    let Some(reader) = reader else {
        return Ok(String::new());
    };
    let mut limited = reader.take((MAX_OUTPUT_BYTES + 1) as u64);
    let mut buffer = Vec::new();
    limited
        .read_to_end(&mut buffer)
        .await
        .map_err(|error| RuntimeError::io("read firewall output", error))?;
    if buffer.len() > MAX_OUTPUT_BYTES {
        return Err(RuntimeError::OutputTooLarge);
    }
    Ok(String::from_utf8_lossy(&buffer).into_owned())
}
