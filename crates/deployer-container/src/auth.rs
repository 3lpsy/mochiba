use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use deployer::DeployError;
use nix::unistd::geteuid;
use uuid::Uuid;

use crate::seed::{auth_dir_path, ensure_state_dir, ensure_under_state_dir, write_private_file};

pub(crate) const MAX_AUTH_FILE_BYTES: u64 = 1_048_576;

/// Verify `path` is a regular file with no symlink ancestors, open non-blocking with `O_NOFOLLOW`, and validate FD metadata.
pub(crate) fn ensure_private_auth_file(path: &Path) -> Result<File, DeployError> {
    let pre_meta = fs::symlink_metadata(path).map_err(|err| match err.kind() {
        ErrorKind::NotFound => DeployError::Unavailable,
        _ => DeployError::Invalid,
    })?;
    if pre_meta.file_type().is_symlink() || !pre_meta.is_file() {
        return Err(DeployError::Invalid);
    }

    let canonical = fs::canonicalize(path).map_err(|err| match err.kind() {
        ErrorKind::NotFound => DeployError::Unavailable,
        _ => DeployError::Invalid,
    })?;
    if canonical != path {
        return Err(DeployError::Invalid);
    }

    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|err| {
            if err.raw_os_error() == Some(nix::libc::ELOOP) {
                DeployError::Invalid
            } else {
                DeployError::Unavailable
            }
        })?;

    let meta = file.metadata().map_err(|_| DeployError::Unavailable)?;
    if !meta.is_file()
        || meta.uid() != geteuid().as_raw()
        || meta.nlink() != 1
        || meta.permissions().mode() & 0o077 != 0
        || meta.len() > MAX_AUTH_FILE_BYTES
    {
        return Err(DeployError::Invalid);
    }
    Ok(file)
}

/// Temporary `0700` Docker `--config` directory containing a `0600` `config.json`, auto-removed on drop.
pub(crate) struct DockerAuthStage {
    dir: PathBuf,
    is_active: bool,
}

impl DockerAuthStage {
    pub(crate) fn stage(state_dir: &Path, id: Uuid, auth_file: &Path) -> Result<Self, DeployError> {
        ensure_state_dir(state_dir)?;
        let file = ensure_private_auth_file(auth_file)?;
        let mut bytes = Vec::new();
        file.take(MAX_AUTH_FILE_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| DeployError::Unavailable)?;
        if bytes.len() as u64 > MAX_AUTH_FILE_BYTES {
            return Err(DeployError::Invalid);
        }

        let dir = auth_dir_path(state_dir, id);
        ensure_under_state_dir(state_dir, &dir)?;
        DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(|err| match err.kind() {
                ErrorKind::AlreadyExists => DeployError::Conflict,
                _ => DeployError::Unavailable,
            })?;

        let stage = Self {
            dir,
            is_active: true,
        };
        write_private_file(&stage.dir, "config.json", &bytes, 0o600)?;
        Ok(stage)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn cleanup(mut self) -> Result<(), DeployError> {
        self.is_active = false;
        deployer_oci::remove_dir_all_nofollow(&self.dir)
    }
}

impl Drop for DockerAuthStage {
    fn drop(&mut self) {
        if self.is_active {
            let _ = deployer_oci::remove_dir_all_nofollow(&self.dir);
        }
    }
}
