use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;

use gatehouse_wire::{
    EnsureValid, FilesystemOperation, FilesystemRequest, FilesystemResponse, RequestId, SessionId,
};

use crate::entry::{entry, is_protected_name};
use crate::{FileOwner, FilesystemAuthorizer, FilesystemError, sys};

#[allow(clippy::struct_excessive_bools)]
pub struct LocalFilesystem {
    pub(crate) root: File,
    pub(crate) session_id: SessionId,
    pub(crate) root_id: String,
    pub(crate) owner: FileOwner,
    pub(crate) is_create_enabled: bool,
    pub(crate) is_mkdir_enabled: bool,
    pub(crate) staging: Option<crate::staging::PrivateStaging>,
    pub(crate) is_write_enabled: bool,
    pub(crate) is_rename_enabled: bool,
    pub(crate) is_delete_enabled: bool,
    pub(crate) is_session_stopped: bool,
    pub(crate) mutation: std::sync::Mutex<()>,
    pub(crate) uploads: std::sync::Mutex<BTreeMap<RequestId, crate::chunked::StagedUpload>>,
}

impl LocalFilesystem {
    /// Pin a trusted workspace directory for the current daemon owner.
    pub fn new(
        path: &Path,
        session_id: SessionId,
        root_id: String,
        is_create_enabled: bool,
    ) -> Result<Self, FilesystemError> {
        Self::new_for_owner(
            path,
            session_id,
            root_id,
            is_create_enabled,
            FileOwner::current(),
        )
    }

    /// Pin a trusted workspace directory with validated ownership handoff for new files.
    pub fn new_for_owner(
        path: &Path,
        session_id: SessionId,
        root_id: String,
        is_create_enabled: bool,
        owner: FileOwner,
    ) -> Result<Self, FilesystemError> {
        let mut filesystem = Self::open_root(path, session_id, root_id, owner)?;
        if is_create_enabled {
            filesystem.is_create_enabled = owner.is_tmpfile_handoff_supported(&filesystem.root)?;
            filesystem.is_mkdir_enabled = owner.is_current();
        }
        Ok(filesystem)
    }

    /// A daemon-only directory permits atomic publication and chunked uploads on the same mount.
    pub fn new_with_staging(
        path: &Path,
        session_id: SessionId,
        root_id: String,
        is_create_enabled: bool,
        staging: &Path,
    ) -> Result<Self, FilesystemError> {
        Self::new_with_staging_for_owner(
            path,
            session_id,
            root_id,
            is_create_enabled,
            staging,
            FileOwner::current(),
        )
    }

    /// Pin a workspace with daemon-private staging and validated ownership handoff for `owner`.
    pub fn new_with_staging_for_owner(
        path: &Path,
        session_id: SessionId,
        root_id: String,
        is_create_enabled: bool,
        staging: &Path,
        owner: FileOwner,
    ) -> Result<Self, FilesystemError> {
        let mut filesystem = Self::open_root(path, session_id, root_id, owner)?;
        if !is_create_enabled {
            return Ok(filesystem);
        }
        if !owner.is_current() {
            // Prefer daemon-private staging + RENAME_NOREPLACE so CAP_CHOWN works without CAP_FOWNER.
            let staging = crate::staging::PrivateStaging::new(staging)?;
            if staging.is_same_mount(&filesystem.root)? {
                if staging.is_handoff_supported(owner)? {
                    filesystem.staging = Some(staging);
                    filesystem.is_create_enabled = true;
                    filesystem.is_mkdir_enabled = true;
                }
                return Ok(filesystem);
            }
            filesystem.is_create_enabled = owner.is_tmpfile_handoff_supported(&filesystem.root)?;
            return Ok(filesystem);
        }
        filesystem.is_mkdir_enabled = true;
        // Attach same-mount staging even when O_TMPFILE works so chunked uploads and attachment staging are enabled.
        let staging = crate::staging::PrivateStaging::new(staging)?;
        if staging.is_same_mount(&filesystem.root)? {
            filesystem.staging = Some(staging);
            filesystem.is_create_enabled = true;
            return Ok(filesystem);
        }
        if owner.is_tmpfile_handoff_supported(&filesystem.root)? {
            filesystem.is_create_enabled = true;
        }
        Ok(filesystem)
    }

    fn open_root(
        path: &Path,
        session_id: SessionId,
        root_id: String,
        owner: FileOwner,
    ) -> Result<Self, FilesystemError> {
        session_id.ensure_valid()?;
        if root_id.is_empty() || root_id.len() > 128 || root_id.contains('\0') {
            return Err(FilesystemError::Unavailable);
        }
        let root = sys::open_root(path)?;
        // Probe containment support now; unsupported kernels must fail closed.
        sys::open(&root, "", libc::O_RDONLY | libc::O_DIRECTORY)?;
        Ok(Self {
            root,
            session_id,
            root_id,
            owner,
            is_create_enabled: false,
            is_mkdir_enabled: false,
            staging: None,
            is_write_enabled: false,
            is_rename_enabled: false,
            is_delete_enabled: false,
            is_session_stopped: false,
            mutation: std::sync::Mutex::new(()),
            uploads: std::sync::Mutex::new(BTreeMap::new()),
        })
    }

    pub fn execute(
        &self,
        authorizer: &dyn FilesystemAuthorizer,
        request: &FilesystemRequest,
    ) -> Result<FilesystemResponse, FilesystemError> {
        request.ensure_valid()?;
        authorizer.ensure_authorized(request)?;
        if request.session_id != self.session_id || request.root_id != self.root_id {
            return Err(FilesystemError::Unauthorized);
        }
        if self.is_session_stopped {
            if !request.operation.is_read_only_browse() {
                return Err(FilesystemError::Unsupported);
            }
            if !self.is_root_linked() {
                return Err(FilesystemError::Unavailable);
            }
        }
        if request.path.split('/').any(is_protected_name) {
            return Err(FilesystemError::Unavailable);
        }
        match &request.operation {
            FilesystemOperation::RestoreWorkspace { .. }
            | FilesystemOperation::RestoreWorkspaceArchive { .. }
            | FilesystemOperation::Git { .. }
            | FilesystemOperation::Changes
            | FilesystemOperation::Diff { .. }
            | FilesystemOperation::StageAttachment { .. } => Err(FilesystemError::Unsupported),
            FilesystemOperation::Capabilities => Ok(self.capabilities()),
            FilesystemOperation::Stat => {
                let file = sys::open(&self.root, &request.path, libc::O_PATH)?;
                Ok(FilesystemResponse::Stat {
                    entry: entry(&request.path, &file.metadata()?)?,
                })
            }
            FilesystemOperation::Read { offset, length } => {
                self.read(&request.path, *offset, *length)
            }
            FilesystemOperation::ReadChunk { offset, length } => {
                self.read_chunk(&request.path, *offset, *length)
            }
            FilesystemOperation::List { after, limit } => {
                self.list(&request.path, after.as_deref(), *limit)
            }
            FilesystemOperation::Write {
                bytes,
                expected_version,
            } => self.write(&request.path, bytes, expected_version),
            FilesystemOperation::Mkdir => self.mkdir(&request.path),
            FilesystemOperation::Rename {
                destination,
                expected_version,
            } => self.rename(&request.path, destination, expected_version),
            FilesystemOperation::Delete { expected_version } => {
                self.delete(&request.path, expected_version)
            }
            FilesystemOperation::Create { bytes } => self.create_single(&request.path, bytes),
            FilesystemOperation::BeginUpload {
                upload_id,
                total_size,
                expected_sha256,
                expected_version,
            } => self.begin_upload(
                &request.path,
                *upload_id,
                *total_size,
                expected_sha256,
                expected_version.as_deref(),
            ),
            FilesystemOperation::WriteChunk {
                upload_id,
                offset,
                is_overwrite,
                data_base64,
            } => self.write_chunk(
                &request.path,
                *upload_id,
                *offset,
                *is_overwrite,
                data_base64,
            ),
            FilesystemOperation::CommitUpload {
                upload_id,
                is_overwrite,
                expected_sha256,
            } => self.commit_upload(&request.path, *upload_id, *is_overwrite, expected_sha256),
            FilesystemOperation::AbortUpload {
                upload_id,
                is_overwrite,
            } => self.abort_upload(&request.path, *upload_id, *is_overwrite),
        }
    }
}
