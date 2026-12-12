use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use deployer::DeployError;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::{ChildStdin, Command};

const MAX_STREAM_BYTES: usize = 1_048_576;

/// Bounded stdout/stderr capture from a container engine CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub is_success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Abstraction over `docker`/`podman` CLI execution for offline testability.
#[async_trait]
pub trait ContainerCommandRunner: Send + Sync {
    async fn run(
        &self,
        binary: &Path,
        args: &[OsString],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<CommandOutput, DeployError>;
}

/// Real container CLI runner enforcing bounded streams, optional piped stdin, and hard timeouts.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemContainerCommandRunner;

#[async_trait]
impl ContainerCommandRunner for SystemContainerCommandRunner {
    async fn run(
        &self,
        binary: &Path,
        args: &[OsString],
        stdin: Option<&[u8]>,
        timeout: Duration,
    ) -> Result<CommandOutput, DeployError> {
        let mut command = Command::new(binary);
        command
            .args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = command.spawn().map_err(|_| DeployError::Unavailable)?;
        let child_stdin = child.stdin.take();
        let stdout = child.stdout.take().ok_or(DeployError::Unavailable)?;
        let stderr = child.stderr.take().ok_or(DeployError::Unavailable)?;
        let stdin_bytes = stdin.map(<[u8]>::to_vec);

        let task = async move {
            let ((), out_bytes, err_bytes) = tokio::try_join!(
                write_stdin(child_stdin, stdin_bytes),
                read_bounded(stdout),
                read_bounded(stderr),
            )?;
            let status = child.wait().await.map_err(|_| DeployError::Unavailable)?;
            Ok(CommandOutput {
                is_success: status.success(),
                stdout: out_bytes,
                stderr: err_bytes,
            })
        };

        tokio::time::timeout(timeout, task)
            .await
            .map_err(|_| DeployError::Unavailable)?
    }
}

async fn write_stdin(
    child_stdin: Option<ChildStdin>,
    payload: Option<Vec<u8>>,
) -> Result<(), DeployError> {
    let (Some(mut pipe), Some(bytes)) = (child_stdin, payload) else {
        return Ok(());
    };
    pipe.write_all(&bytes)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    pipe.shutdown()
        .await
        .map_err(|_| DeployError::Unavailable)?;
    Ok(())
}

async fn read_bounded<R: AsyncRead + Unpin>(reader: R) -> Result<Vec<u8>, DeployError> {
    let mut buf = Vec::new();
    let limit = u64::try_from(MAX_STREAM_BYTES).map_err(|_| DeployError::Unavailable)?;
    reader
        .take(limit + 1)
        .read_to_end(&mut buf)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    if buf.len() > MAX_STREAM_BYTES {
        return Err(DeployError::Unavailable);
    }
    Ok(buf)
}
