use std::{fmt, path::PathBuf, process::Stdio, time::Duration};

use async_trait::async_trait;
use deployer::DeployError;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    process::Command,
};
use zeroize::Zeroizing;

use crate::SshDeployConfig;

pub(crate) const MAX_OUTPUT_BYTES: usize = 256 * 1024;
pub(crate) const PROVISION_TIMEOUT: Duration = Duration::from_secs(120);
pub(crate) const DESTROY_TIMEOUT: Duration = Duration::from_secs(45);
pub(crate) const LIST_TIMEOUT: Duration = Duration::from_secs(30);

/// Single OpenSSH subprocess invocation; `Debug` never prints `stdin` secret bytes.
pub(crate) struct SshInvocation {
    pub bin: PathBuf,
    pub args: Vec<String>,
    pub stdin: Zeroizing<Vec<u8>>,
    pub timeout: Duration,
}

impl fmt::Debug for SshInvocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SshInvocation")
            .field("bin", &self.bin)
            .field("args", &self.args)
            .field("stdin_len", &self.stdin.len())
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// Bounded output captured from an OpenSSH subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SshOutput {
    pub status_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[async_trait]
pub(crate) trait SshRunner: Send + Sync {
    async fn run(&self, invocation: SshInvocation) -> Result<SshOutput, DeployError>;
}

/// Build hardened OpenSSH CLI arguments for an invocation.
pub(crate) fn build_ssh_args(
    config: &SshDeployConfig,
    remote_cmd: String,
    has_stdin: bool,
) -> Vec<String> {
    let mut args = vec!["-F".to_owned(), "/dev/null".to_owned(), "-T".to_owned()];
    if !has_stdin {
        args.push("-n".to_owned());
    }
    args.extend([
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        "StrictHostKeyChecking=yes".to_owned(),
        "-o".to_owned(),
        format!("UserKnownHostsFile={}", config.known_hosts_file.display()),
        "-o".to_owned(),
        "GlobalKnownHostsFile=/dev/null".to_owned(),
        "-o".to_owned(),
        "IdentitiesOnly=yes".to_owned(),
        "-o".to_owned(),
        "ForwardAgent=no".to_owned(),
        "-o".to_owned(),
        "ForwardX11=no".to_owned(),
        "-o".to_owned(),
        "ClearAllForwardings=yes".to_owned(),
        "-o".to_owned(),
        "PermitLocalCommand=no".to_owned(),
        "-o".to_owned(),
        "ControlMaster=no".to_owned(),
        "-o".to_owned(),
        "ControlPath=none".to_owned(),
        "-o".to_owned(),
        format!("ConnectTimeout={}", config.connect_timeout_secs),
        "-o".to_owned(),
        "ServerAliveInterval=15".to_owned(),
        "-o".to_owned(),
        "ServerAliveCountMax=3".to_owned(),
        "-p".to_owned(),
        config.port.to_string(),
        "-i".to_owned(),
        config.identity_file.display().to_string(),
        "--".to_owned(),
        format!("{}@{}", config.username, config.host),
        remote_cmd,
    ]);
    args
}

pub(crate) struct TokioSshRunner;

#[async_trait]
impl SshRunner for TokioSshRunner {
    async fn run(&self, invocation: SshInvocation) -> Result<SshOutput, DeployError> {
        let has_stdin = !invocation.stdin.is_empty();
        let mut cmd = Command::new(&invocation.bin);
        cmd.args(&invocation.args)
            .env_remove("SSH_AUTH_SOCK")
            .env_remove("SSH_AGENT_PID")
            .env_remove("SSH_ASKPASS")
            .env_remove("DISPLAY")
            .env("LC_ALL", "C")
            .stdin(if has_stdin {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().map_err(|_| DeployError::Unavailable)?;
        let stdin_pipe = child.stdin.take();
        let stdout_pipe = child.stdout.take().ok_or(DeployError::Unavailable)?;
        let stderr_pipe = child.stderr.take().ok_or(DeployError::Unavailable)?;
        let stdin_bytes = invocation.stdin;

        tokio::time::timeout(invocation.timeout, async move {
            let write_fut = async move {
                if let Some(mut pipe) = stdin_pipe {
                    // Ignore BrokenPipe so early remote exits (e.g., exit 42) surface their status.
                    let _ = pipe.write_all(&stdin_bytes).await;
                    let _ = pipe.shutdown().await;
                }
            };
            let ((), stdout, stderr) = tokio::join!(
                write_fut,
                read_bounded(stdout_pipe, MAX_OUTPUT_BYTES),
                read_bounded(stderr_pipe, MAX_OUTPUT_BYTES),
            );
            let status = child.wait().await.map_err(|_| DeployError::Unavailable)?;
            Ok(SshOutput {
                status_code: status.code(),
                stdout: stdout.map_err(|_| DeployError::Unavailable)?,
                stderr: stderr.map_err(|_| DeployError::Unavailable)?,
            })
        })
        .await
        .map_err(|_| DeployError::Unavailable)?
    }
}

async fn read_bounded<R: AsyncRead + Unpin>(
    mut reader: R,
    limit: usize,
) -> std::io::Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut chunk = vec![0u8; 8192];
    loop {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        let remaining = limit.saturating_sub(output.len());
        if remaining > 0 {
            output.extend_from_slice(&chunk[..read.min(remaining)]);
        }
    }
    Ok(output)
}
