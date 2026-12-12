//! Workspace capability reporting and single-shot exclusive file creation.

use gatehouse_wire::{FilesystemResponse, MAX_WORKSPACE_UPLOAD_BYTES};

use crate::entry::entry;
use crate::{FilesystemError, LocalFilesystem, sys};

impl LocalFilesystem {
    pub(crate) fn capabilities(&self) -> FilesystemResponse {
        let is_chunked =
            self.staging.is_some() && (self.is_create_enabled || self.is_write_enabled);
        FilesystemResponse::Capabilities {
            is_read_supported: true,
            is_create_supported: self.is_create_enabled,
            is_overwrite_supported: self.is_write_enabled,
            is_write_supported: self.is_write_enabled,
            is_mkdir_supported: self.is_mkdir_enabled,
            is_rename_supported: self.is_rename_enabled,
            is_delete_supported: self.is_delete_enabled,
            is_session_stopped: self.is_session_stopped,
            is_snapshot_supported: false,
            is_chunked_upload_supported: is_chunked,
            max_upload_bytes: if is_chunked {
                MAX_WORKSPACE_UPLOAD_BYTES
            } else {
                0
            },
            is_attachment_staging_supported: self.staging.is_some() && self.is_create_enabled,
        }
    }

    pub(crate) fn create_single(
        &self,
        path: &str,
        bytes: &[u8],
    ) -> Result<FilesystemResponse, FilesystemError> {
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        if !self.is_create_enabled {
            return Err(FilesystemError::Unsupported);
        }
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = sys::open(&self.root, parent, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let file = match &self.staging {
            Some(staging) => staging.create(&parent, name, bytes, self.owner)?,
            None => sys::create(&parent, name, bytes, self.owner)?,
        };
        Ok(FilesystemResponse::Created {
            entry: entry(name, &file.metadata()?)?,
        })
    }
}
