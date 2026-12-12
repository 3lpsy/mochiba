use std::ffi::OsString;

use async_trait::async_trait;
use orch_runtime::RuntimeError;
use tokio::process::Command;

pub(crate) const MAX_DOCKER_OUTPUT_BYTES: usize = 65_536;

/// Bounded captured output from a container CLI invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub is_success: bool,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

/// Mockable CLI runner for `docker` and `podman` control commands.
#[async_trait]
pub trait ContainerCommandRunner: Send + Sync {
    async fn run(
        &self,
        executable: &str,
        args: &[OsString],
        operation: &'static str,
    ) -> Result<CommandOutput, RuntimeError>;
}

/// Production container CLI runner executing the configured binary directly.
#[derive(Debug, Default)]
pub struct SystemContainerCommandRunner;

#[async_trait]
impl ContainerCommandRunner for SystemContainerCommandRunner {
    async fn run(
        &self,
        executable: &str,
        args: &[OsString],
        operation: &'static str,
    ) -> Result<CommandOutput, RuntimeError> {
        let output = Command::new(executable)
            .args(args)
            .output()
            .await
            .map_err(|error| RuntimeError::io(operation, error))?;
        if output.stdout.len() > MAX_DOCKER_OUTPUT_BYTES
            || output.stderr.len() > MAX_DOCKER_OUTPUT_BYTES
        {
            return Err(RuntimeError::OutputTooLarge);
        }
        Ok(CommandOutput {
            is_success: output.status.success(),
            stdout: output.stdout,
            stderr: output.stderr,
        })
    }
}
