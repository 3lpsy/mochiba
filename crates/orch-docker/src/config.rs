use std::path::PathBuf;

use orch_runtime::{ResourceLimits, RuntimeError};

#[derive(Debug, Clone, PartialEq)]
pub struct DockerBackendConfig {
    pub identity_mapping: ContainerIdentityMapping,
    pub executable: String,
    pub state_directory: PathBuf,
    pub outbound_network: String,
    pub default_limits: ResourceLimits,
    pub tmpfs_bytes: u64,
}

impl DockerBackendConfig {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        if self.executable.trim().is_empty()
            || self.executable.len() > 4_096
            || self.executable.contains('\0')
        {
            return Err(RuntimeError::invalid(
                "docker.executable",
                "must be a non-empty command name",
            ));
        }
        if !self.state_directory.is_absolute() {
            return Err(RuntimeError::invalid(
                "docker.state_directory",
                "must be absolute",
            ));
        }
        if self.outbound_network.trim().is_empty()
            || self.outbound_network.starts_with('-')
            || self.outbound_network.len() > 128
        {
            return Err(RuntimeError::invalid(
                "docker.outbound_network",
                "has an invalid network name",
            ));
        }
        if self.tmpfs_bytes == 0 {
            return Err(RuntimeError::invalid(
                "docker.tmpfs_bytes",
                "must be greater than zero",
            ));
        }
        Ok(())
    }
}

/// Only local rootful engines without UID remapping can use host-owned bind mounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerIdentityMapping {
    Host,
}
