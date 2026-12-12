use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_wire::{
    FilesystemResponse, MAX_FILESYSTEM_CHUNK_BYTES, MAX_WORKSPACE_UPLOAD_BYTES, RequestId,
    is_valid_sha256_hex,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq as _;

use crate::entry::{entry, version};
use crate::staging::OwnedPrivateName;
use crate::{FilesystemError, LocalFilesystem, sys};

const MAX_CONCURRENT_UPLOADS: usize = 8;
const MAX_TOTAL_STAGED_BYTES: u64 = 100 * 1024 * 1024;
const UPLOAD_IDLE_TTL: Duration = Duration::from_mins(15);

pub(crate) struct StagedUpload {
    pub(crate) file: File,
    pub(crate) temp: OwnedPrivateName,
    pub(crate) path: String,
    pub(crate) total_size: u64,
    pub(crate) bytes_written: u64,
    pub(crate) expected_sha256: String,
    pub(crate) expected_version: Option<String>,
    pub(crate) hasher: Sha256,
    pub(crate) last_activity: Instant,
}

impl LocalFilesystem {
    pub(crate) fn begin_upload(
        &self,
        path: &str,
        upload_id: RequestId,
        total_size: u64,
        expected_sha256: &str,
        expected_version: Option<&str>,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let staging = self.staging.as_ref().ok_or(FilesystemError::Unsupported)?;
        if total_size > MAX_WORKSPACE_UPLOAD_BYTES || !is_valid_sha256_hex(expected_sha256) {
            return Err(FilesystemError::Unavailable);
        }
        if let Some(expected) = expected_version {
            if !self.is_write_enabled {
                return Err(FilesystemError::Unsupported);
            }
            let meta = sys::open(&self.root, path, libc::O_PATH)?.metadata()?;
            if !meta.is_file() || meta.nlink() != 1 {
                return Err(FilesystemError::Unavailable);
            }
            if meta.uid() != self.owner.uid {
                return Err(FilesystemError::Unsupported);
            }
            if version(&meta) != expected {
                return Err(FilesystemError::Conflict);
            }
        } else if !self.is_create_enabled {
            return Err(FilesystemError::Unsupported);
        }

        let mut uploads = self
            .uploads
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        uploads.retain(|_, staged| staged.last_activity.elapsed() <= UPLOAD_IDLE_TTL);
        if uploads.contains_key(&upload_id) {
            return Err(FilesystemError::Conflict);
        }
        let staged_total: u64 = uploads.values().map(|u| u.total_size).sum();
        if uploads.len() >= MAX_CONCURRENT_UPLOADS
            || staged_total.saturating_add(total_size) > MAX_TOTAL_STAGED_BYTES
        {
            return Err(FilesystemError::Limit);
        }

        let (file, temp) = staging.create_owned_temp(".chunked")?;
        uploads.insert(
            upload_id,
            StagedUpload {
                file,
                temp,
                path: path.to_owned(),
                total_size,
                bytes_written: 0,
                expected_sha256: expected_sha256.to_owned(),
                expected_version: expected_version.map(ToOwned::to_owned),
                hasher: Sha256::new(),
                last_activity: Instant::now(),
            },
        );
        Ok(FilesystemResponse::UploadStarted {
            upload_id,
            chunk_size: MAX_FILESYSTEM_CHUNK_BYTES,
            max_size: MAX_WORKSPACE_UPLOAD_BYTES,
        })
    }

    pub(crate) fn write_chunk(
        &self,
        path: &str,
        upload_id: RequestId,
        offset: u64,
        is_overwrite: bool,
        data_base64: &str,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let bytes = STANDARD
            .decode(data_base64)
            .map_err(|_| FilesystemError::Unavailable)?;
        if bytes.is_empty() || bytes.len() > MAX_FILESYSTEM_CHUNK_BYTES as usize {
            return Err(FilesystemError::Limit);
        }
        let mut uploads = self
            .uploads
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        let staged = uploads
            .get_mut(&upload_id)
            .ok_or(FilesystemError::Conflict)?;
        if staged.path != path || is_overwrite != staged.expected_version.is_some() {
            return Err(FilesystemError::Unauthorized);
        }
        if offset != staged.bytes_written {
            return Err(FilesystemError::Conflict);
        }
        let next = staged
            .bytes_written
            .checked_add(bytes.len() as u64)
            .ok_or(FilesystemError::Limit)?;
        if next > staged.total_size {
            return Err(FilesystemError::Conflict);
        }
        staged.file.write_all(&bytes)?;
        staged.hasher.update(&bytes);
        staged.bytes_written = next;
        staged.last_activity = Instant::now();
        Ok(FilesystemResponse::ChunkWritten {
            upload_id,
            bytes_written: next,
        })
    }

    pub(crate) fn commit_upload(
        &self,
        path: &str,
        upload_id: RequestId,
        is_overwrite: bool,
        expected_sha256: &str,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let staging = self.staging.as_ref().ok_or(FilesystemError::Unsupported)?;
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;

        let mut staged = {
            let mut uploads = self
                .uploads
                .lock()
                .map_err(|_| FilesystemError::Unavailable)?;
            let check = uploads.get(&upload_id).ok_or(FilesystemError::Conflict)?;
            if check.path != path || is_overwrite != check.expected_version.is_some() {
                return Err(FilesystemError::Unauthorized);
            }
            uploads
                .remove(&upload_id)
                .ok_or(FilesystemError::Conflict)?
        };

        if staged.bytes_written != staged.total_size {
            return Err(FilesystemError::Conflict);
        }
        let actual_sha = hex::encode(staged.hasher.finalize());
        if !bool::from(actual_sha.as_bytes().ct_eq(expected_sha256.as_bytes()))
            || !bool::from(
                actual_sha
                    .as_bytes()
                    .ct_eq(staged.expected_sha256.as_bytes()),
            )
        {
            return Err(FilesystemError::Conflict);
        }

        let (parent_path, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = sys::open(&self.root, parent_path, libc::O_RDONLY | libc::O_DIRECTORY)?;
        if let Some(expected_version) = &staged.expected_version {
            if !self.is_write_enabled {
                return Err(FilesystemError::Unsupported);
            }
            let current = sys::open(&parent, name, libc::O_PATH)?;
            let meta = current.metadata()?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.uid() != self.owner.uid
                || version(&meta) != *expected_version
            {
                return Err(FilesystemError::Conflict);
            }
            staged
                .file
                .set_permissions(std::fs::Permissions::from_mode(meta.mode() & 0o777))?;
            self.owner.ensure_fd(&staged.file)?;
            staged.file.sync_all()?;
            sys::replace(staging.root(), staged.temp.as_cstr()?, &parent, name)?;
            staged.temp.disarm();
        } else {
            if !self.is_create_enabled {
                return Err(FilesystemError::Unsupported);
            }
            staged
                .file
                .set_permissions(std::fs::Permissions::from_mode(0o600))?;
            self.owner.ensure_fd(&staged.file)?;
            staged.file.sync_all()?;
            match sys::publish_exclusive(staging.root(), staged.temp.as_cstr()?, &parent, name) {
                Ok(()) => staged.temp.disarm(),
                Err(FilesystemError::Unsupported) if self.owner.is_linkat_publish_supported() => {
                    sys::publish(&staged.file, &parent, name)?;
                    staged.temp.remove()?;
                }
                Err(err) => return Err(err),
            }
        }
        Ok(FilesystemResponse::UploadCommitted {
            entry: entry(name, &staged.file.metadata()?)?,
            sha256: actual_sha,
        })
    }

    pub(crate) fn abort_upload(
        &self,
        path: &str,
        upload_id: RequestId,
        is_overwrite: bool,
    ) -> Result<FilesystemResponse, FilesystemError> {
        let mut uploads = self
            .uploads
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        if let Some(check) = uploads.get(&upload_id) {
            if check.path != path || is_overwrite != check.expected_version.is_some() {
                return Err(FilesystemError::Unauthorized);
            }
            uploads.remove(&upload_id);
        }
        Ok(FilesystemResponse::UploadAborted { upload_id })
    }
}
