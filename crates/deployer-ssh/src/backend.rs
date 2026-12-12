use std::collections::BTreeSet;

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use tracing::warn;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::{
    SshDeployConfig,
    payload::pack_bootstrap_tar,
    runner::{DESTROY_TIMEOUT, LIST_TIMEOUT, PROVISION_TIMEOUT, SshInvocation, build_ssh_args},
    scripts::{build_destroy_command, build_list_command, build_provision_command},
};

const EXIT_CONFLICT: i32 = 42;

#[async_trait]
impl Backend for SshDeployConfig {
    async fn provision(&self, id: Uuid, bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.validate()?;
        let payload = pack_bootstrap_tar(bootstrap)?;
        let remote_cmd = build_provision_command(self, id);
        let invocation = SshInvocation {
            bin: self.ssh_binary(),
            args: build_ssh_args(self, remote_cmd, true),
            stdin: payload,
            timeout: PROVISION_TIMEOUT,
        };

        let result = self.effective_runner().run(invocation).await;
        match result {
            Ok(output) if output.status_code == Some(0) => Ok(()),
            Ok(output) if output.status_code == Some(EXIT_CONFLICT) => Err(DeployError::Conflict),
            Ok(output) => {
                warn!(
                    lease_id = %id,
                    host = %self.host,
                    port = self.port,
                    status_code = ?output.status_code,
                    stderr_bytes = output.stderr.len(),
                    "SSH worker provision failed; attempting rollback destroy"
                );
                let _ = self.destroy(id).await;
                Err(DeployError::Unavailable)
            }
            Err(err) => {
                warn!(
                    lease_id = %id,
                    host = %self.host,
                    port = self.port,
                    "SSH worker provision invocation failed; attempting rollback destroy"
                );
                let _ = self.destroy(id).await;
                Err(err)
            }
        }
    }

    async fn destroy(&self, id: Uuid) -> Result<(), DeployError> {
        self.validate()?;
        let remote_cmd = build_destroy_command(self, id);
        let invocation = SshInvocation {
            bin: self.ssh_binary(),
            args: build_ssh_args(self, remote_cmd, false),
            stdin: Zeroizing::new(Vec::new()),
            timeout: DESTROY_TIMEOUT,
        };

        let output = self.effective_runner().run(invocation).await?;
        if output.status_code == Some(0) {
            return Ok(());
        }
        warn!(
            lease_id = %id,
            host = %self.host,
            port = self.port,
            status_code = ?output.status_code,
            stderr_bytes = output.stderr.len(),
            "SSH worker destroy exited non-zero"
        );
        Err(DeployError::Unavailable)
    }

    async fn list_managed(&self) -> Result<Vec<Uuid>, DeployError> {
        self.validate()?;
        let remote_cmd = build_list_command(self);
        let invocation = SshInvocation {
            bin: self.ssh_binary(),
            args: build_ssh_args(self, remote_cmd, false),
            stdin: Zeroizing::new(Vec::new()),
            timeout: LIST_TIMEOUT,
        };

        let output = self.effective_runner().run(invocation).await?;
        if output.status_code != Some(0) {
            warn!(
                host = %self.host,
                port = self.port,
                status_code = ?output.status_code,
                stderr_bytes = output.stderr.len(),
                "SSH worker list_managed exited non-zero"
            );
            return Err(DeployError::Unavailable);
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut ids = BTreeSet::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let candidate = trimmed.strip_suffix(".service").unwrap_or(trimmed);
            if let Some(id) = Bootstrap::parse_machine_name(candidate) {
                ids.insert(id);
            }
        }
        Ok(ids.into_iter().collect())
    }
}
