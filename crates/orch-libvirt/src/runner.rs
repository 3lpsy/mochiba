use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use async_trait::async_trait;
use orch_runtime::RuntimeError;
use tokio::process::Command;

const MAX_COMMAND_OUTPUT_BYTES: usize = 262_144;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl CommandOutput {
    pub fn is_success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

/// Process execution seam so hypervisor and disk tooling can be mocked in unit tests.
#[async_trait]
pub trait CommandRunner: Send + Sync {
    async fn run(
        &self,
        program: &str,
        args: &[OsString],
        cwd: Option<&Path>,
        timeout: Duration,
    ) -> Result<CommandOutput, RuntimeError>;
}

#[derive(Debug, Default)]
pub struct SystemCommandRunner;

#[async_trait]
impl CommandRunner for SystemCommandRunner {
    async fn run(
        &self,
        program: &str,
        args: &[OsString],
        cwd: Option<&Path>,
        timeout: Duration,
    ) -> Result<CommandOutput, RuntimeError> {
        let mut command = Command::new(program);
        command
            .args(args)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("LC_ALL", "C");
        if let Some(dir) = cwd {
            command.current_dir(dir);
        }
        let output = tokio::time::timeout(timeout, command.output())
            .await
            .map_err(|_| RuntimeError::Timeout("libvirt helper command"))?
            .map_err(|error| RuntimeError::io("run libvirt helper command", error))?;
        if output.stdout.len() > MAX_COMMAND_OUTPUT_BYTES
            || output.stderr.len() > MAX_COMMAND_OUTPUT_BYTES
        {
            return Err(RuntimeError::OutputTooLarge);
        }
        Ok(CommandOutput {
            exit_code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}

pub(crate) fn virsh_args(connection_uri: &str, args: &[&str]) -> Vec<OsString> {
    let mut full = Vec::with_capacity(args.len() + 2);
    full.push(OsString::from("--connect"));
    full.push(OsString::from(connection_uri));
    full.extend(args.iter().map(OsString::from));
    full
}

pub(crate) fn is_missing_domain(stderr: &[u8]) -> bool {
    let text = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    text.contains("domain not found")
        || text.contains("no domain with matching")
        || text.contains("failed to get domain")
}

pub(crate) fn is_not_running_domain(stderr: &[u8]) -> bool {
    String::from_utf8_lossy(stderr)
        .to_ascii_lowercase()
        .contains("domain is not running")
}
