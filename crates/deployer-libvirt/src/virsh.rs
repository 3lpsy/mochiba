use std::path::PathBuf;
use std::time::Duration;

use deployer::{Bootstrap, DeployError};
use tokio::process::Command;
use uuid::Uuid;

use crate::LibvirtConfig;
use crate::domain::{METADATA_NS, parse_lease_directory};
use crate::prepare::run_command;

const VIRSH_QUERY_TIMEOUT: Duration = Duration::from_secs(15);
const VIRSH_STOP_TIMEOUT: Duration = Duration::from_secs(30);

impl LibvirtConfig {
    pub(crate) fn virsh_command(&self) -> Command {
        let mut command = Command::new(&self.tools.virsh);
        command
            .arg("--connect")
            .arg(&self.connection)
            .kill_on_drop(true)
            .env("LC_ALL", "C");
        command
    }

    pub(crate) async fn list_domain_uuids(&self) -> Result<Vec<Uuid>, DeployError> {
        let output = tokio::time::timeout(
            VIRSH_QUERY_TIMEOUT,
            self.virsh_command()
                .args(["list", "--all", "--uuid"])
                .output(),
        )
        .await
        .map_err(|_| DeployError::Unavailable)?
        .map_err(|_| DeployError::Unavailable)?;
        if !output.status.success() {
            return Err(DeployError::Unavailable);
        }
        let stdout = std::str::from_utf8(&output.stdout).map_err(|_| DeployError::Unavailable)?;
        let mut uuids = Vec::new();
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(uuid) = Uuid::parse_str(trimmed) {
                uuids.push(uuid);
            }
        }
        Ok(uuids)
    }

    pub(crate) async fn domain_name(&self, id: Uuid) -> Result<Option<String>, DeployError> {
        let output = tokio::time::timeout(
            VIRSH_QUERY_TIMEOUT,
            self.virsh_command()
                .arg("domname")
                .arg(id.to_string())
                .output(),
        )
        .await
        .map_err(|_| DeployError::Unavailable)?
        .map_err(|_| DeployError::Unavailable)?;
        if !output.status.success() {
            return Ok(None);
        }
        let name = std::str::from_utf8(&output.stdout)
            .map_err(|_| DeployError::Unavailable)?
            .trim()
            .to_owned();
        Ok(Some(name))
    }

    pub(crate) async fn domain_directory(&self, id: Uuid) -> Option<PathBuf> {
        let output = tokio::time::timeout(
            VIRSH_QUERY_TIMEOUT,
            self.virsh_command()
                .args(["metadata", &id.to_string(), METADATA_NS])
                .output(),
        )
        .await
        .ok()?
        .ok()?;
        if !output.status.success() {
            return None;
        }
        let xml = std::str::from_utf8(&output.stdout).ok()?;
        parse_lease_directory(xml).map(PathBuf::from)
    }

    pub(crate) async fn is_domain_present(&self, id: Uuid) -> Result<bool, DeployError> {
        let uuids = self.list_domain_uuids().await?;
        if !uuids.contains(&id) {
            return Ok(false);
        }
        let Some(name) = self.domain_name(id).await? else {
            // A transient domain can vanish between list and domname; treat as absent if gone.
            return if self.list_domain_uuids().await?.contains(&id) {
                Err(DeployError::Conflict)
            } else {
                Ok(false)
            };
        };
        if name != Bootstrap::machine_name(id) {
            return Err(DeployError::Conflict);
        }
        Ok(true)
    }

    pub(crate) async fn stop_and_undefine(&self, id: Uuid) -> Result<(), DeployError> {
        let id_str = id.to_string();
        let _ = run_command(
            self.virsh_command().arg("destroy").arg(&id_str),
            VIRSH_STOP_TIMEOUT,
        )
        .await;
        if self.is_domain_present(id).await? {
            let _ = run_command(
                self.virsh_command().arg("undefine").arg(&id_str),
                VIRSH_STOP_TIMEOUT,
            )
            .await;
        }
        if self.is_domain_present(id).await? {
            return Err(DeployError::Unavailable);
        }
        Ok(())
    }
}
