use std::sync::Arc;

use gatehouse_wire::{FilesystemRequest, FilesystemResponse, RequestId, SessionId};

use crate::CoreError;
use crate::session::ManagedSession;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionAttachmentChunk {
    pub chunk: Vec<u8>,
    pub offset: u64,
    pub total_size: u64,
}

#[async_trait::async_trait]
pub trait SessionAttachmentSource: Send + Sync {
    async fn fetch_chunk(
        &self,
        session_id: SessionId,
        attachment_id: RequestId,
        offset: u64,
    ) -> Result<SessionAttachmentChunk, CoreError>;
}

#[cfg(target_os = "linux")]
pub(in crate::manager) async fn stage_attachment(
    session: &Arc<ManagedSession>,
    fallback_source: Option<&Arc<dyn SessionAttachmentSource>>,
    request: &FilesystemRequest,
    attachment_id: RequestId,
    target_path: &str,
    expected_size: u64,
    expected_sha256: &str,
) -> Result<FilesystemResponse, CoreError> {
    let source = session
        .session_attachments
        .as_ref()
        .or(fallback_source)
        .cloned()
        .ok_or(orch_filesystem::FilesystemError::Unsupported)?;
    let filesystem = session
        .filesystem
        .0
        .as_ref()
        .ok_or(CoreError::SessionUnavailable)?
        .clone();

    let target_owned = target_path.to_owned();
    let sha_owned = expected_sha256.to_owned();
    let fs_begin = Arc::clone(&filesystem);
    let mut handle = tokio::task::spawn_blocking(move || {
        fs_begin.begin_attachment_stage(&target_owned, expected_size, &sha_owned)
    })
    .await
    .map_err(|_| CoreError::SessionUnavailable)??;

    let mut offset = 0u64;
    while offset < expected_size {
        let piece = source
            .fetch_chunk(request.session_id, attachment_id, offset)
            .await?;
        if piece.offset != offset
            || piece.total_size != expected_size
            || piece.chunk.is_empty()
            || offset
                .checked_add(piece.chunk.len() as u64)
                .is_none_or(|end| end > expected_size)
        {
            return Err(orch_filesystem::FilesystemError::Conflict.into());
        }
        let chunk = piece.chunk;
        let chunk_len = chunk.len() as u64;
        handle = tokio::task::spawn_blocking(move || {
            handle.write_chunk(&chunk)?;
            Ok::<_, orch_filesystem::FilesystemError>(handle)
        })
        .await
        .map_err(|_| CoreError::SessionUnavailable)??;
        offset += chunk_len;
    }

    tokio::task::spawn_blocking(move || filesystem.commit_attachment_stage(handle))
        .await
        .map_err(|_| CoreError::SessionUnavailable)?
        .map_err(Into::into)
}
