use std::path::{Path, PathBuf};

use async_trait::async_trait;
use orch_runtime::RuntimeError;

use super::scratch::format_ext4_drive_with_owner;

/// Stages a verified host workspace directory into a private Firecracker ext4 drive image.
#[async_trait]
pub trait WorkspaceDriveBuilder: Send + Sync {
    async fn build_workspace_ext4(
        &self,
        source_dir: &Path,
        destination: &Path,
        size_mib: u64,
        owner: (u32, u32),
    ) -> Result<(), RuntimeError>;
}

/// Production `WorkspaceDriveBuilder` backed by `mkfs.ext4 -d`.
pub struct SystemWorkspaceDriveBuilder {
    mkfs_ext4_bin: PathBuf,
}

impl SystemWorkspaceDriveBuilder {
    pub fn new(mkfs_ext4_bin: impl Into<PathBuf>) -> Self {
        Self {
            mkfs_ext4_bin: mkfs_ext4_bin.into(),
        }
    }
}

#[async_trait]
impl WorkspaceDriveBuilder for SystemWorkspaceDriveBuilder {
    async fn build_workspace_ext4(
        &self,
        source_dir: &Path,
        destination: &Path,
        size_mib: u64,
        owner: (u32, u32),
    ) -> Result<(), RuntimeError> {
        let mkfs = self.mkfs_ext4_bin.to_str().ok_or_else(|| {
            RuntimeError::invalid("firecracker.mkfs_ext4_bin", "must be valid UTF-8")
        })?;
        if !source_dir.is_dir() {
            return Err(RuntimeError::invalid(
                "staged_workspace",
                "staged workspace directory does not exist",
            ));
        }
        format_ext4_drive_with_owner(
            mkfs,
            destination,
            size_mib,
            "workspace",
            Some(source_dir),
            owner,
        )
        .await
    }
}
