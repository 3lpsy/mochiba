use crate::ServerError;
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;

pub(super) const SNIFF_PREFIX_BYTES: usize = 8 * 1024;

pub struct StagedBlob {
    pub(super) temp_path: Option<PathBuf>,
    pub(super) file: tokio::fs::File,
    pub(super) hasher: Sha256,
    pub(super) bytes_written: u64,
    pub(super) max_bytes: u64,
    pub(super) prefix: Vec<u8>,
}

impl StagedBlob {
    pub async fn write_chunk(&mut self, chunk: &[u8]) -> Result<(), ServerError> {
        let next = self
            .bytes_written
            .checked_add(chunk.len() as u64)
            .ok_or(ServerError::Invalid)?;
        if next > self.max_bytes {
            return Err(ServerError::Invalid);
        }
        self.file
            .write_all(chunk)
            .await
            .map_err(|_| ServerError::Unavailable)?;
        self.hasher.update(chunk);
        if self.prefix.len() < SNIFF_PREFIX_BYTES {
            let take = (SNIFF_PREFIX_BYTES - self.prefix.len()).min(chunk.len());
            self.prefix.extend_from_slice(&chunk[..take]);
        }
        self.bytes_written = next;
        Ok(())
    }

    pub async fn finish(mut self) -> Result<FinishedBlob, ServerError> {
        self.file
            .flush()
            .await
            .map_err(|_| ServerError::Unavailable)?;
        self.file
            .sync_all()
            .await
            .map_err(|_| ServerError::Unavailable)?;
        let sha256 = hex::encode(self.hasher.clone().finalize());
        Ok(FinishedBlob {
            temp_path: self.temp_path.take(),
            byte_size: self.bytes_written,
            sha256,
            prefix: std::mem::take(&mut self.prefix),
        })
    }
}

impl Drop for StagedBlob {
    fn drop(&mut self) {
        if let Some(path) = self.temp_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub struct FinishedBlob {
    temp_path: Option<PathBuf>,
    pub byte_size: u64,
    pub sha256: String,
    pub prefix: Vec<u8>,
}

impl FinishedBlob {
    pub fn temp_path(&self) -> Result<&Path, ServerError> {
        self.temp_path.as_deref().ok_or(ServerError::Unavailable)
    }

    pub async fn commit(mut self, target: &Path) -> Result<(), ServerError> {
        let source = self.temp_path.take().ok_or(ServerError::Unavailable)?;
        if tokio::fs::rename(&source, target).await.is_err() {
            let _ = fs::remove_file(&source);
            return Err(ServerError::Unavailable);
        }
        Ok(())
    }
}

impl Drop for FinishedBlob {
    fn drop(&mut self) {
        if let Some(path) = self.temp_path.take() {
            let _ = fs::remove_file(path);
        }
    }
}

pub(super) fn ensure_private_dir(path: &Path) -> Result<(), ServerError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
        if let Ok(meta) = fs::symlink_metadata(path) {
            if !meta.is_dir() {
                return Err(ServerError::Invalid);
            }
            if meta.uid() != nix::unistd::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
                return Err(ServerError::Invalid);
            }
            return Ok(());
        }
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(path)
            .map_err(|_| ServerError::Unavailable)?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| ServerError::Unavailable)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        fs::create_dir_all(path).map_err(|_| ServerError::Unavailable)
    }
}

pub(super) async fn create_private_file(path: &Path) -> Result<tokio::fs::File, ServerError> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        opts.mode(0o600).custom_flags(nix::libc::O_NOFOLLOW);
    }
    opts.open(path).await.map_err(|_| ServerError::Unavailable)
}

pub(super) async fn open_regular_file(path: &Path) -> Result<(tokio::fs::File, u64), ServerError> {
    let mut opts = tokio::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        opts.custom_flags(nix::libc::O_NOFOLLOW);
    }
    let file = opts.open(path).await.map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            ServerError::NotFound
        } else {
            ServerError::Unavailable
        }
    })?;
    let meta = file
        .metadata()
        .await
        .map_err(|_| ServerError::Unavailable)?;
    if !meta.is_file() {
        return Err(ServerError::Invalid);
    }
    Ok((file, meta.len()))
}
