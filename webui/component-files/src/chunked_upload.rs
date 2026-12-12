//! Streaming 256 KiB `Blob::slice` workspace upload (single-shot <= 64 KiB, chunked <= 50 MiB).

use std::cell::Cell;
use std::rc::Rc;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, FilesystemOperation, FilesystemResponse, MAX_FILESYSTEM_CHUNK_BYTES, RequestId,
    SessionId,
};
use sha2::{Digest as _, Sha256};

const SINGLE_SHOT_BYTES: u64 = 65_536;

/// Uploads a browser `File` to the session workspace without loading 50 MiB into WASM heap.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub(crate) async fn upload_browser_file(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    target_path: String,
    file: web_sys::File,
    total_size: u64,
    is_chunked_supported: bool,
    cancel_flag: Rc<Cell<bool>>,
    mut on_progress: impl FnMut(&str, u64, u64),
) -> Result<(), String> {
    let blob: web_sys::Blob = file.into();

    if total_size <= SINGLE_SHOT_BYTES {
        on_progress("Uploading...", 0, total_size);
        let bytes = read_blob_slice(&blob, 0, total_size).await?;
        if cancel_flag.get() {
            return Err("Upload cancelled.".into());
        }
        return match mochiba_webui_provider_workbench::fs::request(
            client,
            actor,
            session,
            target_path,
            FilesystemOperation::Create { bytes },
        )
        .await?
        {
            FilesystemResponse::Created { .. } => {
                on_progress("Uploaded", total_size, total_size);
                Ok(())
            }
            _ => Err("Unexpected upload response.".into()),
        };
    }

    if !is_chunked_supported {
        return Err("This runtime only supports single-shot uploads up to 64 KiB.".into());
    }

    // Pass 1: incremental SHA-256 over 256 KiB Blob slices (~512 KiB peak WASM RAM).
    let chunk_len = u64::from(MAX_FILESYSTEM_CHUNK_BYTES);
    let mut hasher = Sha256::new();
    let mut offset = 0_u64;
    while offset < total_size {
        if cancel_flag.get() {
            return Err("Upload cancelled.".into());
        }
        let end = (offset + chunk_len).min(total_size);
        let slice = read_blob_slice(&blob, offset, end).await?;
        hasher.update(&slice);
        offset = end;
        on_progress("Hashing...", offset, total_size);
    }
    let expected_sha256 = hex::encode(hasher.finalize());

    if cancel_flag.get() {
        return Err("Upload cancelled.".into());
    }

    // Pass 2: BeginUpload -> sequential 256 KiB WriteChunk -> CommitUpload.
    let upload_id = RequestId::new();
    let FilesystemResponse::UploadStarted { chunk_size, .. } =
        mochiba_webui_provider_workbench::fs::request(
            client,
            actor,
            session,
            target_path.clone(),
            FilesystemOperation::BeginUpload {
                upload_id,
                total_size,
                expected_sha256: expected_sha256.clone(),
                expected_version: None,
            },
        )
        .await?
    else {
        return Err("Unexpected chunked upload start response.".into());
    };

    let step = u64::from(chunk_size.clamp(1, MAX_FILESYSTEM_CHUNK_BYTES));
    let mut sent = 0_u64;
    while sent < total_size {
        if cancel_flag.get() {
            let _ = abort_upload(client, actor, session, &target_path, upload_id).await;
            return Err("Upload cancelled.".into());
        }
        let end = (sent + step).min(total_size);
        let slice = read_blob_slice(&blob, sent, end).await?;
        let data_base64 = STANDARD.encode(&slice);
        match mochiba_webui_provider_workbench::fs::request(
            client,
            actor,
            session,
            target_path.clone(),
            FilesystemOperation::WriteChunk {
                upload_id,
                offset: sent,
                is_overwrite: false,
                data_base64,
            },
        )
        .await
        {
            Ok(FilesystemResponse::ChunkWritten { .. }) => {
                sent = end;
                on_progress("Uploading...", sent, total_size);
            }
            Ok(_) => {
                let _ = abort_upload(client, actor, session, &target_path, upload_id).await;
                return Err("Unexpected chunk write response.".into());
            }
            Err(err) => {
                let _ = abort_upload(client, actor, session, &target_path, upload_id).await;
                return Err(err);
            }
        }
    }

    if cancel_flag.get() {
        let _ = abort_upload(client, actor, session, &target_path, upload_id).await;
        return Err("Upload cancelled.".into());
    }

    on_progress("Finalizing...", total_size, total_size);
    match mochiba_webui_provider_workbench::fs::request(
        client,
        actor,
        session,
        target_path,
        FilesystemOperation::CommitUpload {
            upload_id,
            is_overwrite: false,
            expected_sha256,
        },
    )
    .await?
    {
        FilesystemResponse::UploadCommitted { .. } => Ok(()),
        _ => Err("Unexpected upload commit response.".into()),
    }
}

async fn abort_upload(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: &str,
    upload_id: RequestId,
) -> Result<FilesystemResponse, String> {
    mochiba_webui_provider_workbench::fs::request(
        client,
        actor,
        session,
        path.to_owned(),
        FilesystemOperation::AbortUpload {
            upload_id,
            is_overwrite: false,
        },
    )
    .await
}

#[allow(clippy::cast_precision_loss)]
async fn read_blob_slice(blob: &web_sys::Blob, start: u64, end: u64) -> Result<Vec<u8>, String> {
    let slice = blob
        .slice_with_f64_and_f64(start as f64, end as f64)
        .map_err(|_| "Could not slice browser file.".to_owned())?;
    let buf = wasm_bindgen_futures::JsFuture::from(slice.array_buffer())
        .await
        .map_err(|_| "Could not read file slice.".to_owned())?;
    Ok(js_sys::Uint8Array::new(&buf).to_vec())
}
