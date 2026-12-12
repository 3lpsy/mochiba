//! Workspace file loader using `Stat` for media/large files and `Read`/`ReadChunk` for UTF-8 text.

use std::future::Future;

use base64::{Engine as _, engine::general_purpose::STANDARD};
use gatehouse_webui_api::{Client, workspace_content_url};
use gatehouse_wire::{
    ActorId, FilesystemEntry, FilesystemOperation, FilesystemResponse, MAX_FILESYSTEM_CHUNK_BYTES,
    SessionId,
};
use mochiba_webui_component_media::{MediaKind, classify_media};

use crate::{Document, OpenFile};

pub const MAX_EDITABLE_TEXT_BYTES: u64 = 1_048_576;
pub const SINGLE_SHOT_MAX_BYTES: u64 = 65_536;

struct OpenTarget {
    path: String,
    media_kind: MediaKind,
    content_url: String,
    can_write: bool,
}

impl OpenTarget {
    fn binary_doc(self, version: String, size: u64, kind: MediaKind) -> Document {
        Document {
            file: OpenFile {
                path: self.path,
                text: String::new(),
                version,
                is_complete: true,
                is_text: false,
                size,
                media_kind: kind,
                content_url: self.content_url,
            },
            is_write_supported: self.can_write,
        }
    }

    fn text_or_binary(
        self,
        bytes: Vec<u8>,
        version: String,
        is_complete: bool,
        size: u64,
    ) -> Document {
        match String::from_utf8(bytes) {
            Ok(text) => Document {
                file: OpenFile {
                    path: self.path,
                    text,
                    version,
                    is_complete,
                    is_text: true,
                    size,
                    media_kind: self.media_kind,
                    content_url: self.content_url,
                },
                is_write_supported: self.can_write,
            },
            Err(_) => self.binary_doc(version, size, MediaKind::Binary),
        }
    }
}

/// Opens a workspace file via streaming URL for media/large files or full UTF-8 read up to 1 MiB.
pub async fn open_workspace_file(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    known_size: Option<u64>,
    can_write: bool,
) -> Result<Document, String> {
    open_workspace_file_with(
        session,
        path,
        known_size,
        can_write,
        |req_path, operation| super::request(client, actor, session, req_path, operation),
    )
    .await
}

pub(super) async fn open_workspace_file_with<F, Fut>(
    session: SessionId,
    path: String,
    known_size: Option<u64>,
    can_write: bool,
    mut dispatch: F,
) -> Result<Document, String>
where
    F: FnMut(String, FilesystemOperation) -> Fut,
    Fut: Future<Output = Result<FilesystemResponse, String>>,
{
    let media_kind = classify_media(None, &path);
    let content_url = workspace_content_url(session, &path, false);
    let target = OpenTarget {
        path,
        media_kind,
        content_url,
        can_write,
    };

    if target.media_kind.is_binary_stream()
        || known_size.is_some_and(|size| size > MAX_EDITABLE_TEXT_BYTES)
    {
        let entry = stat_file(&target.path, &mut dispatch).await?;
        let kind = target.media_kind;
        return Ok(target.binary_doc(entry.version, entry.size, kind));
    }

    if known_size.is_some_and(|size| size > SINGLE_SHOT_MAX_BYTES) {
        return open_chunked_text(target, &mut dispatch).await;
    }

    let FilesystemResponse::Read {
        bytes,
        version,
        is_eof,
    } = dispatch(
        target.path.clone(),
        FilesystemOperation::Read {
            offset: 0,
            length: u32::try_from(SINGLE_SHOT_MAX_BYTES).unwrap_or(65_536),
        },
    )
    .await?
    else {
        return Err("Unexpected file response.".into());
    };

    if !is_eof {
        let entry = stat_file(&target.path, &mut dispatch).await?;
        if entry.size <= MAX_EDITABLE_TEXT_BYTES {
            return open_chunked_text(target, &mut dispatch).await;
        }
        return Ok(target.binary_doc(entry.version, entry.size, MediaKind::Binary));
    }

    let size = bytes.len() as u64;
    Ok(target.text_or_binary(bytes, version, true, size))
}

async fn stat_file<F, Fut>(path: &str, dispatch: &mut F) -> Result<FilesystemEntry, String>
where
    F: FnMut(String, FilesystemOperation) -> Fut,
    Fut: Future<Output = Result<FilesystemResponse, String>>,
{
    match dispatch(path.to_owned(), FilesystemOperation::Stat).await? {
        FilesystemResponse::Stat { entry } => Ok(entry),
        _ => Err("Unexpected file stat response.".into()),
    }
}

async fn open_chunked_text<F, Fut>(target: OpenTarget, dispatch: &mut F) -> Result<Document, String>
where
    F: FnMut(String, FilesystemOperation) -> Fut,
    Fut: Future<Output = Result<FilesystemResponse, String>>,
{
    let mut all = Vec::new();
    let mut offset = 0_u64;
    let mut expected_version: Option<String> = None;

    let total_size = loop {
        let FilesystemResponse::ReadChunk {
            data_base64,
            version,
            total_size: observed_total,
            is_eof,
        } = dispatch(
            target.path.clone(),
            FilesystemOperation::ReadChunk {
                offset,
                length: MAX_FILESYSTEM_CHUNK_BYTES,
            },
        )
        .await?
        else {
            return Err("Unexpected chunk read response.".into());
        };
        if let Some(prev) = &expected_version
            && prev != &version
        {
            return Err(
                "The file changed while loading. Reopen it to inspect the latest version.".into(),
            );
        }
        expected_version = Some(version);
        let decoded = STANDARD
            .decode(data_base64)
            .map_err(|_| "Invalid base64 chunk from runtime.".to_owned())?;
        if decoded.is_empty() && !is_eof {
            return Err("Empty chunk returned before end of file.".into());
        }
        offset = offset.saturating_add(decoded.len() as u64);
        all.extend_from_slice(&decoded);
        if is_eof || all.len() as u64 >= MAX_EDITABLE_TEXT_BYTES {
            break observed_total;
        }
    };

    let version = expected_version.unwrap_or_default();
    let is_complete = offset >= total_size;
    Ok(target.text_or_binary(all, version, is_complete, total_size))
}
