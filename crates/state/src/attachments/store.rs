use crate::ServerError;
use gatehouse_wire::{RequestId, SessionId};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

use super::staged::{
    SNIFF_PREFIX_BYTES, StagedBlob, create_private_file, ensure_private_dir, open_regular_file,
};

/// Private disk-backed store for session attachments and bounded image previews.
pub struct AttachmentStore {
    root: PathBuf,
}

impl AttachmentStore {
    pub fn new(root: impl Into<PathBuf>) -> Result<Self, ServerError> {
        let root = root.into();
        ensure_private_dir(&root)?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn session_dir(&self, session_id: SessionId) -> PathBuf {
        self.root.join(session_id.to_string())
    }

    pub fn blob_path(&self, session_id: SessionId, attachment_id: RequestId) -> PathBuf {
        self.session_dir(session_id)
            .join(format!("{attachment_id}.blob"))
    }

    pub fn preview_path(&self, session_id: SessionId, attachment_id: RequestId) -> PathBuf {
        self.session_dir(session_id)
            .join(format!("{attachment_id}.preview"))
    }

    pub async fn begin_blob(
        &self,
        session_id: SessionId,
        max_bytes: u64,
    ) -> Result<StagedBlob, ServerError> {
        let dir = self.session_dir(session_id);
        tokio::task::spawn_blocking(move || ensure_private_dir(&dir))
            .await
            .map_err(|_| ServerError::Unavailable)??;
        let temp_path = self
            .session_dir(session_id)
            .join(format!(".tmp-{}", RequestId::new()));
        let file = create_private_file(&temp_path).await?;
        Ok(StagedBlob {
            temp_path: Some(temp_path),
            file,
            hasher: Sha256::new(),
            bytes_written: 0,
            max_bytes,
            prefix: Vec::with_capacity(SNIFF_PREFIX_BYTES),
        })
    }

    pub async fn write_preview(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
        bytes: &[u8],
    ) -> Result<(), ServerError> {
        let mut staged = self.begin_blob(session_id, bytes.len() as u64).await?;
        staged.write_chunk(bytes).await?;
        let finished = staged.finish().await?;
        finished
            .commit(&self.preview_path(session_id, attachment_id))
            .await
    }

    pub async fn open_blob(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
    ) -> Result<(tokio::fs::File, u64), ServerError> {
        open_regular_file(&self.blob_path(session_id, attachment_id)).await
    }

    pub async fn open_preview(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
    ) -> Result<(tokio::fs::File, u64), ServerError> {
        open_regular_file(&self.preview_path(session_id, attachment_id)).await
    }

    pub async fn read_blob_range(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
        offset: u64,
        max_len: usize,
    ) -> Result<(Vec<u8>, u64), ServerError> {
        let (mut file, total) = self.open_blob(session_id, attachment_id).await?;
        if offset > total {
            return Err(ServerError::Invalid);
        }
        file.seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(|_| ServerError::Unavailable)?;
        let remaining = usize::try_from(total - offset)
            .unwrap_or(max_len)
            .min(max_len);
        let mut buffer = vec![0u8; remaining];
        file.read_exact(&mut buffer)
            .await
            .map_err(|_| ServerError::Unavailable)?;
        Ok((buffer, total))
    }

    pub async fn remove_attachment(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
    ) -> Result<(), ServerError> {
        for path in [
            self.blob_path(session_id, attachment_id),
            self.preview_path(session_id, attachment_id),
        ] {
            if let Err(err) = tokio::fs::remove_file(&path).await
                && err.kind() != std::io::ErrorKind::NotFound
            {
                return Err(ServerError::Unavailable);
            }
        }
        Ok(())
    }

    pub async fn remove_session_dir(&self, session_id: SessionId) -> Result<(), ServerError> {
        let dir = self.session_dir(session_id);
        tokio::task::spawn_blocking(move || match fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(ServerError::Unavailable),
        })
        .await
        .map_err(|_| ServerError::Unavailable)?
    }

    pub fn list_session_dirs(&self) -> Result<Vec<SessionId>, ServerError> {
        let entries = fs::read_dir(&self.root).map_err(|_| ServerError::Unavailable)?;
        let mut ids = Vec::new();
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str()
                && let Ok(id) = name.parse::<SessionId>()
            {
                ids.push(id);
            }
        }
        Ok(ids)
    }

    pub fn sweep_stale_temps(&self, max_age: Duration) -> Result<usize, ServerError> {
        let cutoff = SystemTime::now()
            .checked_sub(max_age)
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut removed = 0;
        let Ok(sessions) = fs::read_dir(&self.root) else {
            return Ok(0);
        };
        for session_entry in sessions.flatten() {
            let path = session_entry.path();
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let Ok(files) = fs::read_dir(&path) else {
                continue;
            };
            for file in files.flatten() {
                let name = file.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if !(name.starts_with(".tmp-") || name.starts_with(".staging-")) {
                    continue;
                }
                let file_path = file.path();
                let Ok(meta) = fs::symlink_metadata(&file_path) else {
                    continue;
                };
                if meta.is_file()
                    && meta.modified().is_ok_and(|m| m <= cutoff)
                    && fs::remove_file(&file_path).is_ok()
                {
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }
}
