use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use gatehouse_wire::{RequestId, SessionAttachment, SessionId};
use mochiba_extractors::Actor;
use mochiba_session_attachments::{SessionAttachments as _, content_headers};
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio_util::io::ReaderStream;

use crate::range::{ParsedRange, apply_content_headers, parse_byte_range, range_not_satisfiable};

#[derive(Deserialize)]
pub struct UploadQuery {
    pub filename: String,
    #[serde(default)]
    pub attachment_id: Option<RequestId>,
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct DownloadQuery {
    #[serde(default)]
    pub download: Option<u8>,
}

pub async fn upload(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
    Query(query): Query<UploadQuery>,
    body: Body,
) -> Result<Json<SessionAttachment>, ServerError> {
    let attachment = server
        .upload_attachment_stream(
            &actor,
            id,
            query.filename,
            query.attachment_id,
            query.expected_sha256,
            body.into_data_stream(),
        )
        .await?;
    Ok(Json(attachment))
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<SessionId>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let items = server.list_session_attachments(&actor, id).await?;
    Ok(Json(serde_json::json!({ "items": items })))
}

pub async fn download(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, attachment_id)): Path<(SessionId, RequestId)>,
    Query(query): Query<DownloadQuery>,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    let (meta, mut file, total_size) = server
        .open_attachment_blob(&actor, id, attachment_id)
        .await?;
    let force_download = query.download == Some(1);
    let security = content_headers(&meta.media_type, &meta.filename, force_download);

    match parse_byte_range(&headers, total_size) {
        ParsedRange::Unsatisfiable => Ok(range_not_satisfiable(total_size)),
        ParsedRange::Full => {
            let stream = ReaderStream::new(file);
            let mut response = (StatusCode::OK, Body::from_stream(stream)).into_response();
            apply_content_headers(response.headers_mut(), &security, total_size, None);
            Ok(response)
        }
        ParsedRange::Partial(range) => {
            file.seek(std::io::SeekFrom::Start(range.start))
                .await
                .map_err(|_| ServerError::Unavailable)?;
            let length = range.len();
            let stream = ReaderStream::new(file.take(length));
            let mut response =
                (StatusCode::PARTIAL_CONTENT, Body::from_stream(stream)).into_response();
            apply_content_headers(
                response.headers_mut(),
                &security,
                length,
                Some((range, total_size)),
            );
            Ok(response)
        }
    }
}

pub async fn delete(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path((id, attachment_id)): Path<(SessionId, RequestId)>,
) -> Result<Json<serde_json::Value>, ServerError> {
    server
        .delete_unreferenced_attachment(&actor, id, attachment_id)
        .await?;
    Ok(Json(serde_json::json!({ "deleted": true })))
}
