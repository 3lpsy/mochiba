use gatehouse_wire::{
    FilesystemResponse, MAX_ATTACHMENT_FILE_BYTES, STAGED_ATTACHMENTS_DIR, is_valid_sha256_hex,
    is_valid_staged_attachment_path,
};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use subtle::ConstantTimeEq as _;

use crate::entry::{entry, version};
use crate::staging::OwnedPrivateName;
use crate::{FilesystemError, LocalFilesystem, sys};

pub struct AttachmentStageHandle {
    file: File,
    temp: OwnedPrivateName,
    hasher: Sha256,
    bytes_written: u64,
    expected_size: u64,
    expected_sha256: String,
    target_path: String,
}

impl AttachmentStageHandle {
    pub fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), FilesystemError> {
        let next = self
            .bytes_written
            .checked_add(bytes.len() as u64)
            .ok_or(FilesystemError::Limit)?;
        if next > self.expected_size {
            return Err(FilesystemError::Conflict);
        }
        self.file.write_all(bytes)?;
        self.hasher.update(bytes);
        self.bytes_written = next;
        Ok(())
    }
}

impl LocalFilesystem {
    /// Open a daemon-private temp file for streaming a session attachment before publication.
    pub fn begin_attachment_stage(
        &self,
        target_path: &str,
        expected_size: u64,
        expected_sha256: &str,
    ) -> Result<AttachmentStageHandle, FilesystemError> {
        if self.is_session_stopped || !self.is_create_enabled {
            return Err(FilesystemError::Unsupported);
        }
        if !is_valid_staged_attachment_path(target_path)
            || expected_size == 0
            || expected_size > MAX_ATTACHMENT_FILE_BYTES
            || !is_valid_sha256_hex(expected_sha256)
        {
            return Err(FilesystemError::Unavailable);
        }
        let staging = self.staging.as_ref().ok_or(FilesystemError::Unsupported)?;
        let (file, temp) = staging.create_owned_temp(".chunked")?;
        Ok(AttachmentStageHandle {
            file,
            temp,
            hasher: Sha256::new(),
            bytes_written: 0,
            expected_size,
            expected_sha256: expected_sha256.to_owned(),
            target_path: target_path.to_owned(),
        })
    }

    /// Verify digest and atomically publish a staged attachment into `.mochiba-attachments/`,
    /// treating an already-present identical file owned by the session user as idempotent.
    pub fn commit_attachment_stage(
        &self,
        mut handle: AttachmentStageHandle,
    ) -> Result<FilesystemResponse, FilesystemError> {
        if self.is_session_stopped || !self.is_create_enabled {
            return Err(FilesystemError::Unsupported);
        }
        let staging = self.staging.as_ref().ok_or(FilesystemError::Unsupported)?;
        if handle.bytes_written != handle.expected_size {
            return Err(FilesystemError::Conflict);
        }
        let actual_sha = hex::encode(handle.hasher.finalize());
        if !bool::from(
            actual_sha
                .as_bytes()
                .ct_eq(handle.expected_sha256.as_bytes()),
        ) {
            return Err(FilesystemError::Conflict);
        }

        let leaf = handle
            .target_path
            .strip_prefix(".mochiba-attachments/")
            .ok_or(FilesystemError::Unavailable)?;

        let _guard = self
            .mutation
            .lock()
            .map_err(|_| FilesystemError::Unavailable)?;
        let att_dir = ensure_attachments_dir(self, staging)?;

        handle
            .file
            .set_permissions(std::fs::Permissions::from_mode(0o600))?;
        self.owner.ensure_fd(&handle.file)?;
        handle.file.sync_all()?;

        match sys::publish_exclusive(staging.root(), handle.temp.as_cstr()?, &att_dir, leaf) {
            Ok(()) => {
                handle.temp.disarm();
                let meta_entry = entry(leaf, &handle.file.metadata()?)?;
                Ok(FilesystemResponse::AttachmentStaged {
                    path: handle.target_path,
                    entry: meta_entry,
                    sha256: actual_sha,
                })
            }
            Err(FilesystemError::Conflict) => {
                // Idempotent retry: accept an existing identical regular file owned by the session.
                let existing = verify_idempotent_existing(
                    &att_dir,
                    leaf,
                    self.owner.uid,
                    handle.expected_size,
                    &handle.expected_sha256,
                )?;
                Ok(FilesystemResponse::AttachmentStaged {
                    path: handle.target_path,
                    entry: existing,
                    sha256: handle.expected_sha256,
                })
            }
            Err(FilesystemError::Unsupported) if self.owner.is_linkat_publish_supported() => {
                match sys::publish(&handle.file, &att_dir, leaf) {
                    Ok(()) => {
                        handle.temp.remove()?;
                        let meta_entry = entry(leaf, &handle.file.metadata()?)?;
                        Ok(FilesystemResponse::AttachmentStaged {
                            path: handle.target_path,
                            entry: meta_entry,
                            sha256: actual_sha,
                        })
                    }
                    Err(FilesystemError::Conflict) => {
                        let existing = verify_idempotent_existing(
                            &att_dir,
                            leaf,
                            self.owner.uid,
                            handle.expected_size,
                            &handle.expected_sha256,
                        )?;
                        Ok(FilesystemResponse::AttachmentStaged {
                            path: handle.target_path,
                            entry: existing,
                            sha256: handle.expected_sha256,
                        })
                    }
                    Err(err) => Err(err),
                }
            }
            Err(err) => Err(err),
        }
    }
}

fn ensure_attachments_dir(
    fs: &LocalFilesystem,
    staging: &crate::staging::PrivateStaging,
) -> Result<File, FilesystemError> {
    if let Ok(dir) = sys::open(
        &fs.root,
        STAGED_ATTACHMENTS_DIR,
        libc::O_RDONLY | libc::O_DIRECTORY,
    ) {
        let meta = dir.metadata()?;
        if !meta.is_dir() || meta.uid() != fs.owner.uid {
            return Err(FilesystemError::Unauthorized);
        }
        return Ok(dir);
    }
    match staging.mkdir(&fs.root, STAGED_ATTACHMENTS_DIR, fs.owner) {
        Ok(dir) => Ok(dir),
        Err(FilesystemError::Conflict) => {
            let dir = sys::open(
                &fs.root,
                STAGED_ATTACHMENTS_DIR,
                libc::O_RDONLY | libc::O_DIRECTORY,
            )?;
            let meta = dir.metadata()?;
            if !meta.is_dir() || meta.uid() != fs.owner.uid {
                return Err(FilesystemError::Unauthorized);
            }
            Ok(dir)
        }
        Err(err) => Err(err),
    }
}

fn verify_idempotent_existing(
    att_dir: &File,
    leaf: &str,
    expected_uid: u32,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<gatehouse_wire::FilesystemEntry, FilesystemError> {
    let descriptor = sys::open(att_dir, leaf, libc::O_PATH)?;
    let before = descriptor.metadata()?;
    if !before.is_file()
        || before.nlink() != 1
        || before.uid() != expected_uid
        || before.len() != expected_size
    {
        return Err(FilesystemError::Conflict);
    }
    let mut file = File::open(format!("/proc/self/fd/{}", descriptor.as_raw_fd()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024].into_boxed_slice();
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > expected_size {
            return Err(FilesystemError::Conflict);
        }
        hasher.update(&buf[..n]);
    }
    let after = file.metadata()?;
    if total != expected_size || version(&before) != version(&after) {
        return Err(FilesystemError::Conflict);
    }
    let actual_sha = hex::encode(hasher.finalize());
    if !bool::from(actual_sha.as_bytes().ct_eq(expected_sha256.as_bytes())) {
        return Err(FilesystemError::Conflict);
    }
    entry(leaf, &after)
}
