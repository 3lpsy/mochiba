use axum::{
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use mochiba_session_attachments::ContentHeaders;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ByteRange {
    pub start: u64,
    pub end: u64,
}

impl ByteRange {
    pub(crate) const fn len(self) -> u64 {
        self.end - self.start + 1
    }
}

pub(crate) enum ParsedRange {
    Full,
    Partial(ByteRange),
    Unsatisfiable,
}

/// Parse a single HTTP `Range: bytes=...` header against a known `total_size`.
pub(crate) fn parse_byte_range(headers: &HeaderMap, total_size: u64) -> ParsedRange {
    let Some(raw) = headers.get(header::RANGE) else {
        return ParsedRange::Full;
    };
    let Ok(text) = raw.to_str() else {
        return ParsedRange::Unsatisfiable;
    };
    let Some(spec) = text.trim().strip_prefix("bytes=") else {
        return ParsedRange::Unsatisfiable;
    };
    // Multi-range requests are rejected cleanly rather than allocating multipart buffers.
    if spec.contains(',') || total_size == 0 {
        return ParsedRange::Unsatisfiable;
    }
    let Some((start_s, end_s)) = spec.trim().split_once('-') else {
        return ParsedRange::Unsatisfiable;
    };
    let (start, end) = if start_s.is_empty() {
        let Ok(suffix) = end_s.parse::<u64>() else {
            return ParsedRange::Unsatisfiable;
        };
        if suffix == 0 {
            return ParsedRange::Unsatisfiable;
        }
        let start = total_size.saturating_sub(suffix);
        (start, total_size - 1)
    } else {
        let Ok(start) = start_s.parse::<u64>() else {
            return ParsedRange::Unsatisfiable;
        };
        if start >= total_size {
            return ParsedRange::Unsatisfiable;
        }
        let end = if end_s.is_empty() {
            total_size - 1
        } else {
            let Ok(parsed_end) = end_s.parse::<u64>() else {
                return ParsedRange::Unsatisfiable;
            };
            if parsed_end < start {
                return ParsedRange::Unsatisfiable;
            }
            parsed_end.min(total_size - 1)
        };
        (start, end)
    };
    ParsedRange::Partial(ByteRange { start, end })
}

pub(crate) fn range_not_satisfiable(total_size: u64) -> Response {
    let mut response = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    if let Ok(val) = HeaderValue::from_str(&format!("bytes */{total_size}")) {
        response.headers_mut().insert(header::CONTENT_RANGE, val);
    }
    response
        .headers_mut()
        .insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    response
}

pub(crate) fn apply_content_headers(
    headers: &mut HeaderMap,
    content: &ContentHeaders,
    content_length: u64,
    partial: Option<(ByteRange, u64)>,
) {
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(val) = HeaderValue::from_str(&content.content_type) {
        headers.insert(header::CONTENT_TYPE, val);
    }
    if let Ok(val) = HeaderValue::from_str(&content.content_disposition) {
        headers.insert(header::CONTENT_DISPOSITION, val);
    }
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(content.content_security_policy),
    );
    if let Ok(val) = HeaderValue::from_str(&content_length.to_string()) {
        headers.insert(header::CONTENT_LENGTH, val);
    }
    if let Some((range, total)) = partial
        && let Ok(val) =
            HeaderValue::from_str(&format!("bytes {}-{}/{total}", range.start, range.end))
    {
        headers.insert(header::CONTENT_RANGE, val);
    }
}
