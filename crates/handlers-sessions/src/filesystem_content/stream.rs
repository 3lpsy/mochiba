//! HTTP `Range` streaming response builder for workspace files.

use axum::{
    body::Body,
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
};
use bytes::Bytes;
use futures_util::stream;
use gatehouse_wire::{
    MAX_FILESYSTEM_CHUNK_BYTES, MAX_WORKSPACE_UPLOAD_BYTES, SessionId, is_protected_workspace_name,
};
use mochiba_session_attachments::{classify, content_headers};
use mochiba_state::{Gatehouse, Principal, ServerError};

use super::chunks::{read_verified_chunk, stat_file};
use crate::filesystem::ContentQuery;
use crate::range::{
    ByteRange, ParsedRange, apply_content_headers, parse_byte_range, range_not_satisfiable,
};

const SNIFF_READ_BYTES: u32 = 8 * 1024;

pub(crate) async fn stream_content(
    server: Gatehouse,
    actor: Principal,
    session_id: SessionId,
    query: ContentQuery,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    let path = query.path;
    if path.is_empty() || path.split('/').any(is_protected_workspace_name) {
        return Err(ServerError::Invalid);
    }
    let filename = path.rsplit('/').next().unwrap_or("file").to_owned();
    let force_download = query.download == Some(1);

    let entry = stat_file(&server, &actor, session_id, &path).await?;
    if entry.is_directory || entry.size > MAX_WORKSPACE_UPLOAD_BYTES {
        return Err(ServerError::Invalid);
    }
    let total_size = entry.size;
    let expected_version = entry.version;

    if total_size == 0 {
        if headers.contains_key(axum::http::header::RANGE) {
            return Ok(range_not_satisfiable(0));
        }
        let security = content_headers("application/octet-stream", &filename, force_download);
        let mut response = (StatusCode::OK, Body::empty()).into_response();
        apply_content_headers(response.headers_mut(), &security, 0, None);
        return Ok(response);
    }

    let (status, range, partial_meta) = match parse_byte_range(&headers, total_size) {
        ParsedRange::Unsatisfiable => return Ok(range_not_satisfiable(total_size)),
        ParsedRange::Full => (
            StatusCode::OK,
            ByteRange {
                start: 0,
                end: total_size - 1,
            },
            None,
        ),
        ParsedRange::Partial(r) => (StatusCode::PARTIAL_CONTENT, r, Some((r, total_size))),
    };

    let first_len = chunk_length(range.start, range.end);
    let first_bytes = read_verified_chunk(
        &server,
        &actor,
        session_id,
        &path,
        range.start,
        first_len,
        &expected_version,
    )
    .await?;

    // For mid-file Range seeks, sniff the file's real header at offset 0 for accurate CSP.
    let sniff_prefix = if range.start == 0 {
        first_bytes.clone()
    } else {
        let head_len =
            u32::try_from(total_size.min(u64::from(SNIFF_READ_BYTES))).unwrap_or(SNIFF_READ_BYTES);
        read_verified_chunk(
            &server,
            &actor,
            session_id,
            &path,
            0,
            head_len,
            &expected_version,
        )
        .await?
    };

    let media_type = classify(&filename, &sniff_prefix)
        .map_or("application/octet-stream", |detected| detected.media_type);
    let security = content_headers(media_type, &filename, force_download);

    let next_offset = range.start + first_bytes.len() as u64;
    let state = StreamState {
        server,
        actor,
        session_id,
        path,
        expected_version,
        next_offset,
        end: range.end,
        first: Some(Bytes::from(first_bytes)),
    };
    let body_stream = stream::unfold(state, next_chunk);
    let mut response = (status, Body::from_stream(body_stream)).into_response();
    apply_content_headers(response.headers_mut(), &security, range.len(), partial_meta);
    Ok(response)
}

struct StreamState {
    server: Gatehouse,
    actor: Principal,
    session_id: SessionId,
    path: String,
    expected_version: String,
    next_offset: u64,
    end: u64,
    first: Option<Bytes>,
}

async fn next_chunk(
    mut state: StreamState,
) -> Option<(Result<Bytes, std::io::Error>, StreamState)> {
    if let Some(first) = state.first.take() {
        return Some((Ok(first), state));
    }
    if state.next_offset > state.end {
        return None;
    }
    let len = chunk_length(state.next_offset, state.end);
    match read_verified_chunk(
        &state.server,
        &state.actor,
        state.session_id,
        &state.path,
        state.next_offset,
        len,
        &state.expected_version,
    )
    .await
    {
        Ok(bytes) if bytes.is_empty() => None,
        Ok(bytes) => {
            state.next_offset += bytes.len() as u64;
            Some((Ok(Bytes::from(bytes)), state))
        }
        Err(_) => {
            state.next_offset = state.end.saturating_add(1);
            Some((
                Err(std::io::Error::other(
                    "workspace file stream aborted or changed concurrently",
                )),
                state,
            ))
        }
    }
}

fn chunk_length(offset: u64, end: u64) -> u32 {
    let remaining = end.saturating_sub(offset).saturating_add(1);
    u32::try_from(remaining.min(u64::from(MAX_FILESYSTEM_CHUNK_BYTES)))
        .unwrap_or(MAX_FILESYSTEM_CHUNK_BYTES)
}
