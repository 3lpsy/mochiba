use crate::{
    FilesystemError, LocalFilesystem,
    entry::{entry, version},
    staging::PrivateStaging,
    sys,
};
use gatehouse_wire::FilesystemResponse;
use std::{os::unix::fs::MetadataExt, path::Path};

impl LocalFilesystem {
    pub fn with_writes(
        mut self,
        staging: &Path,
        is_enabled: bool,
    ) -> Result<Self, FilesystemError> {
        if is_enabled {
            let staging = PrivateStaging::new(staging)?;
            if !staging.is_same_mount(&self.root)? {
                tracing::warn!(
                    reason = "different_or_unverified_mount",
                    "workspace replacement disabled: private staging must share the workspace mount"
                );
            } else if !staging.is_handoff_supported(self.owner)? {
                tracing::warn!(
                    reason = "ownership_handoff_unsupported",
                    "workspace replacement disabled: daemon cannot assign staged file ownership"
                );
            } else {
                self.staging = Some(staging);
                self.is_write_enabled = true;
                self.is_rename_enabled = true;
            }
        } else {
            self.is_write_enabled = false;
            self.is_rename_enabled = false;
        }
        Ok(self)
    }
    pub(crate) fn write(
        &self,
        path: &str,
        bytes: &[u8],
        expected: &str,
    ) -> Result<FilesystemResponse, FilesystemError> {
        if !self.is_write_enabled {
            return Err(FilesystemError::Unsupported);
        }
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = sys::open(&self.root, parent, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let current = sys::open(&parent, name, libc::O_PATH)?;
        let metadata = current.metadata()?;
        if !metadata.is_file() || metadata.nlink() != 1 {
            return Err(FilesystemError::Unavailable);
        }
        if metadata.uid() != self.owner.uid {
            return Err(FilesystemError::Unsupported);
        }
        if version(&metadata) != expected {
            return Err(FilesystemError::Conflict);
        }
        let staging = self.staging.as_ref().ok_or(FilesystemError::Unsupported)?;
        let file = staging.replace(
            &parent,
            name,
            bytes,
            metadata.mode() & 0o777,
            self.owner,
            || {
                let current = sys::open(&parent, name, libc::O_PATH)?;
                let metadata = current.metadata()?;
                if !metadata.is_file()
                    || metadata.nlink() != 1
                    || metadata.uid() != self.owner.uid
                    || version(&metadata) != expected
                {
                    return Err(FilesystemError::Conflict);
                }
                Ok(())
            },
        )?;
        Ok(FilesystemResponse::Written {
            entry: entry(name, &file.metadata()?)?,
        })
    }
}
