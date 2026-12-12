use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use gatehouse_wire::FilesystemResponse;
use nix::errno::Errno;
use nix::fcntl::{RenameFlags, renameat2};
use nix::sys::stat::{Mode, mkdirat};
use nix::unistd::{UnlinkatFlags, unlinkat};

use crate::entry::{entry, is_protected_name, version};
use crate::staging::PrivateStaging;
use crate::{FilesystemError, LocalFilesystem, sys};

impl LocalFilesystem {
    /// Enable or disable `rename` operations when the target owner is supported.
    pub fn with_renames(mut self, is_enabled: bool) -> Result<Self, FilesystemError> {
        self.is_rename_enabled = is_enabled && self.is_owner_mutation_supported()?;
        Ok(self)
    }

    /// Enable or disable `delete` operations using the already attached staging or current owner.
    pub fn with_deletes(mut self, is_enabled: bool) -> Result<Self, FilesystemError> {
        self.is_delete_enabled = is_enabled && self.is_owner_mutation_supported()?;
        Ok(self)
    }

    /// Enable or disable `delete` operations, probing `staging` for distinct-UID ownership handoff.
    pub fn with_deletes_with_staging(
        mut self,
        staging: &Path,
        is_enabled: bool,
    ) -> Result<Self, FilesystemError> {
        if !is_enabled {
            self.is_delete_enabled = false;
            return Ok(self);
        }
        if self.owner.is_current() {
            self.is_delete_enabled = true;
            return Ok(self);
        }
        if let Some(existing) = &self.staging {
            self.is_delete_enabled = existing.is_handoff_supported(self.owner)?;
            return Ok(self);
        }
        let candidate = PrivateStaging::new(staging)?;
        if candidate.is_same_mount(&self.root)? && candidate.is_handoff_supported(self.owner)? {
            self.staging = Some(candidate);
            self.is_delete_enabled = true;
        } else {
            self.is_delete_enabled = false;
        }
        Ok(self)
    }

    /// Clone the pinned workspace root as a stopped, strictly read-only filesystem handle.
    pub fn as_stopped_read_only(&self) -> Result<Self, FilesystemError> {
        let root = self.root.try_clone()?;
        Ok(Self {
            root,
            session_id: self.session_id,
            root_id: self.root_id.clone(),
            owner: self.owner,
            is_create_enabled: false,
            is_mkdir_enabled: false,
            is_write_enabled: false,
            is_rename_enabled: false,
            is_delete_enabled: false,
            is_session_stopped: true,
            staging: None,
            mutation: std::sync::Mutex::new(()),
            uploads: std::sync::Mutex::new(std::collections::BTreeMap::new()),
        })
    }

    /// True when the pinned workspace root directory still exists on disk.
    pub fn is_root_linked(&self) -> bool {
        let Ok(metadata) = self.root.metadata() else {
            return false;
        };
        if !metadata.is_dir() || metadata.nlink() == 0 {
            return false;
        }
        // Some FUSE/overlay mounts keep a non-zero nlink on unlinked FDs, so also check procfs.
        if let Ok(target) = std::fs::read_link(format!("/proc/self/fd/{}", self.root.as_raw_fd()))
            && target.as_os_str().as_bytes().ends_with(b" (deleted)")
            && std::fs::symlink_metadata(&target).is_err()
        {
            return false;
        }
        true
    }

    fn is_owner_mutation_supported(&self) -> Result<bool, FilesystemError> {
        if self.owner.is_current() {
            return Ok(true);
        }
        if let Some(staging) = &self.staging {
            return staging.is_handoff_supported(self.owner);
        }
        self.owner.is_tmpfile_handoff_supported(&self.root)
    }

    pub(crate) fn mkdir(&self, path: &str) -> Result<FilesystemResponse, FilesystemError> {
        if !self.is_mkdir_enabled {
            return Err(FilesystemError::Unsupported);
        }
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = sys::open(&self.root, parent, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let directory = if let Some(staging) = &self.staging {
            staging.mkdir(&parent, name, self.owner)?
        } else if self.owner.is_current() {
            mkdirat(&parent, name, Mode::S_IRWXU).map_err(std::io::Error::from)?;
            let directory = sys::open(&parent, name, libc::O_RDONLY | libc::O_DIRECTORY)?;
            self.owner.ensure_fd(&directory)?;
            directory
        } else {
            return Err(FilesystemError::Unsupported);
        };
        Ok(FilesystemResponse::DirectoryCreated {
            entry: entry(name, &directory.metadata()?)?,
        })
    }

    pub(crate) fn rename(
        &self,
        path: &str,
        destination: &str,
        expected: &str,
    ) -> Result<FilesystemResponse, FilesystemError> {
        if !self.is_rename_enabled {
            return Err(FilesystemError::Unsupported);
        }
        if destination.split('/').any(is_protected_name)
            || destination == path
            || is_nested(path, destination)
            || is_nested(destination, path)
        {
            return Err(FilesystemError::Unavailable);
        }
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        let (src_parent_path, src_name) = path.rsplit_once('/').unwrap_or(("", path));
        let (dst_parent_path, dst_name) = destination.rsplit_once('/').unwrap_or(("", destination));
        let src_parent = sys::open(
            &self.root,
            src_parent_path,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        let dst_parent = sys::open(
            &self.root,
            dst_parent_path,
            libc::O_RDONLY | libc::O_DIRECTORY,
        )?;
        let current = sys::open(&src_parent, src_name, libc::O_PATH)?;
        let metadata = current.metadata()?;
        ensure_mutable_target(&metadata, self.owner.uid, expected)?;
        renameat2(
            &src_parent,
            src_name,
            &dst_parent,
            dst_name,
            RenameFlags::RENAME_NOREPLACE,
        )
        .map_err(map_rename_error)?;
        Ok(FilesystemResponse::Renamed {
            entry: entry(dst_name, &current.metadata()?)?,
        })
    }

    pub(crate) fn delete(
        &self,
        path: &str,
        expected: &str,
    ) -> Result<FilesystemResponse, FilesystemError> {
        if !self.is_delete_enabled {
            return Err(FilesystemError::Unsupported);
        }
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        let (parent_path, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = sys::open(&self.root, parent_path, libc::O_RDONLY | libc::O_DIRECTORY)?;
        let current = sys::open(&parent, name, libc::O_PATH)?;
        let metadata = current.metadata()?;
        ensure_mutable_target(&metadata, self.owner.uid, expected)?;
        let flags = if metadata.is_dir() {
            UnlinkatFlags::RemoveDir
        } else {
            UnlinkatFlags::NoRemoveDir
        };
        unlinkat(&parent, name, flags).map_err(std::io::Error::from)?;
        Ok(FilesystemResponse::Deleted)
    }
}

fn ensure_mutable_target(
    metadata: &std::fs::Metadata,
    expected_uid: u32,
    expected_version: &str,
) -> Result<(), FilesystemError> {
    if !(metadata.is_dir() || (metadata.is_file() && metadata.nlink() == 1)) {
        return Err(FilesystemError::Unavailable);
    }
    if metadata.uid() != expected_uid {
        return Err(FilesystemError::Unsupported);
    }
    if version(metadata) != expected_version {
        return Err(FilesystemError::Conflict);
    }
    Ok(())
}

fn is_nested(prefix: &str, candidate: &str) -> bool {
    candidate
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn map_rename_error(errno: Errno) -> FilesystemError {
    match errno {
        Errno::EINVAL | Errno::ENOSYS | Errno::EOPNOTSUPP => FilesystemError::Unsupported,
        _ => std::io::Error::from(errno).into(),
    }
}
