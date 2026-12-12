//! Workspace file saver using single-shot `Write` (<= 64 KiB) or chunked overwrite (<= 1 MiB).

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, FilesystemEntry, FilesystemOperation, FilesystemResponse, MAX_FILESYSTEM_CHUNK_BYTES,
    RequestId, SessionId,
};
use mochiba_webui_provider_workbench::fs::{FsError, request_typed};
use sha2::{Digest as _, Sha256};

use super::read::{MAX_EDITABLE_TEXT_BYTES, SINGLE_SHOT_MAX_BYTES};

/// Saves UTF-8 edits via single-shot `Write` (<= 64 KiB) or chunked overwrite (<= 1 MiB).
pub(crate) async fn save_workspace_file(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    text: &str,
    expected_version: String,
) -> Result<FilesystemEntry, FsError> {
    let bytes = text.as_bytes();
    if bytes.len() as u64 > MAX_EDITABLE_TEXT_BYTES {
        return Err(FsError::TooLarge);
    }
    if bytes.len() as u64 <= SINGLE_SHOT_MAX_BYTES {
        return match request_typed(
            client,
            actor,
            session,
            path,
            FilesystemOperation::Write {
                bytes: bytes.to_vec(),
                expected_version,
            },
        )
        .await?
        {
            FilesystemResponse::Written { entry } => Ok(entry),
            _ => Err(FsError::Other("Unexpected save response.".into())),
        };
    }

    let upload_id = RequestId::new();
    let expected_sha256 = hex::encode(Sha256::digest(bytes));
    let FilesystemResponse::UploadStarted { chunk_size, .. } = request_typed(
        client,
        actor,
        session,
        path.clone(),
        FilesystemOperation::BeginUpload {
            upload_id,
            total_size: bytes.len() as u64,
            expected_sha256: expected_sha256.clone(),
            expected_version: Some(expected_version),
        },
    )
    .await?
    else {
        return Err(FsError::Other(
            "Unexpected chunked save start response.".into(),
        ));
    };

    let step = usize::try_from(chunk_size.clamp(1, MAX_FILESYSTEM_CHUNK_BYTES)).unwrap_or(262_144);
    let mut offset = 0_usize;
    while offset < bytes.len() {
        let end = (offset + step).min(bytes.len());
        let write_res = request_typed(
            client,
            actor,
            session,
            path.clone(),
            FilesystemOperation::WriteChunk {
                upload_id,
                offset: offset as u64,
                is_overwrite: true,
                data_base64: STANDARD.encode(&bytes[offset..end]),
            },
        )
        .await;
        if let Err(err) = write_res {
            let _ = request_typed(
                client,
                actor,
                session,
                path,
                FilesystemOperation::AbortUpload {
                    upload_id,
                    is_overwrite: true,
                },
            )
            .await;
            return Err(err);
        }
        offset = end;
    }

    match request_typed(
        client,
        actor,
        session,
        path,
        FilesystemOperation::CommitUpload {
            upload_id,
            is_overwrite: true,
            expected_sha256,
        },
    )
    .await?
    {
        FilesystemResponse::UploadCommitted { entry, .. } => Ok(entry),
        _ => Err(FsError::Other("Unexpected save commit response.".into())),
    }
}
