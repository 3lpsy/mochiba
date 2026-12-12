use axum::http::{HeaderMap, HeaderName, HeaderValue, header};
use mochiba_state::{Gatehouse, ServerError};

pub(super) const MAX_PREVIEW_BODY_BYTES: usize = 16 * 1024 * 1024;
const PREVIEW_HOP_HEADER: &str = "x-gatehouse-preview-hop";

pub(super) fn preview_origin_parts(
    server: &Gatehouse,
) -> Result<(&str, url::Url, String), ServerError> {
    let expected = server.preview_origin().ok_or(ServerError::Unavailable)?;
    let origin = url::Url::parse(expected).map_err(|_| ServerError::Invalid)?;
    let authority = origin[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
    Ok((expected, origin, authority))
}

pub(super) fn ensure_preview_request_headers(
    headers: &HeaderMap,
    authority: &str,
    expected_origin: &str,
) -> Result<(), ServerError> {
    if headers.get(header::HOST).and_then(|v| v.to_str().ok()) != Some(authority)
        || headers
            .get(header::ORIGIN)
            .is_some_and(|v| v.to_str().ok() != Some(expected_origin))
        || headers.contains_key(PREVIEW_HOP_HEADER)
    {
        return Err(ServerError::Forbidden);
    }
    ensure_content_length_bounded(headers)
}

pub(super) fn split_preview_path(path: &str) -> Result<(String, String), ServerError> {
    let rest = path.strip_prefix("/p/").ok_or(ServerError::NotFound)?;
    let (token, suffix) = rest.split_once('/').ok_or(ServerError::NotFound)?;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ServerError::Unauthenticated);
    }
    Ok((token.to_owned(), suffix.to_owned()))
}

fn ensure_content_length_bounded(headers: &HeaderMap) -> Result<(), ServerError> {
    if let Some(raw) = headers.get(header::CONTENT_LENGTH) {
        let length = raw
            .to_str()
            .map_err(|_| ServerError::Invalid)?
            .trim()
            .parse::<usize>()
            .map_err(|_| ServerError::Invalid)?;
        if length > MAX_PREVIEW_BODY_BYTES {
            return Err(ServerError::PayloadTooLarge);
        }
    }
    Ok(())
}

// Strip RFC 9110 hop-by-hop and Connection-nominated headers so upstreams cannot strip security headers.
fn strip_hop_by_hop_headers(headers: &mut HeaderMap, preserve_upgrade: bool) {
    let nominated: Vec<HeaderName> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .filter_map(|name| HeaderName::from_bytes(name.as_bytes()).ok())
        .collect();
    headers.remove(header::CONNECTION);
    for name in nominated {
        if preserve_upgrade && name == header::UPGRADE {
            continue;
        }
        headers.remove(&name);
    }
    for name in [
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailer",
        "transfer-encoding",
    ] {
        headers.remove(name);
    }
    if preserve_upgrade {
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    } else {
        headers.remove(header::UPGRADE);
    }
}

pub(super) fn request_headers(
    headers: &mut HeaderMap,
    authority: &str,
    scheme: &str,
    port: u16,
    is_upgrade: bool,
) -> Result<(), ServerError> {
    strip_hop_by_hop_headers(headers, is_upgrade);
    for name in [
        "cookie",
        "authorization",
        "origin",
        "referer",
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "x-forwarded-prefix",
        "x-forwarded-port",
    ] {
        headers.remove(name);
    }
    // Rewrite Host to 127.0.0.1:<port> so dev servers with host-header checks accept proxied traffic.
    headers.insert(
        header::HOST,
        HeaderValue::from_str(&format!("127.0.0.1:{port}")).map_err(|_| ServerError::Invalid)?,
    );
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_str(authority).map_err(|_| ServerError::Invalid)?,
    );
    headers.insert(
        "x-forwarded-proto",
        HeaderValue::from_str(scheme).map_err(|_| ServerError::Invalid)?,
    );
    headers.insert(PREVIEW_HOP_HEADER, HeaderValue::from_static("1"));
    Ok(())
}

pub(super) fn response_headers(
    headers: &mut HeaderMap,
    server: &Gatehouse,
    token: &str,
    port: u16,
    is_switching_protocols: bool,
) -> Result<(), ServerError> {
    strip_hop_by_hop_headers(headers, is_switching_protocols);
    for name in [
        "set-cookie",
        "x-frame-options",
        "access-control-allow-origin",
        "access-control-allow-credentials",
        "service-worker-allowed",
        "clear-site-data",
        "strict-transport-security",
    ] {
        headers.remove(name);
    }
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "service-worker-allowed",
        HeaderValue::from_str(&format!("/p/{token}/")).map_err(|_| ServerError::Invalid)?,
    );
    let frame = HeaderValue::from_str(&format!(
        "frame-ancestors 'self' {}",
        server.browser_origin().ok_or(ServerError::Invalid)?
    ))
    .map_err(|_| ServerError::Invalid)?;
    headers.append(header::CONTENT_SECURITY_POLICY, frame);
    if let Some(raw_location) = headers
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned)
        && let Some(rewritten) = rewrite_location(&raw_location, token, port)
    {
        let value = HeaderValue::from_str(&rewritten).map_err(|_| ServerError::Invalid)?;
        headers.insert(header::LOCATION, value);
    }
    Ok(())
}

fn rewrite_location(location: &str, token: &str, port: u16) -> Option<String> {
    if location.starts_with('/') && !location.starts_with("//") {
        return Some(format!("/p/{token}{location}"));
    }
    let parsed = url::Url::parse(location).ok()?;
    if parsed.scheme() != "http"
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.port() != Some(port)
        || !matches!(parsed.host_str(), Some("127.0.0.1" | "localhost"))
    {
        return None;
    }
    let path = parsed.path();
    if !path.starts_with('/') || path.starts_with("//") {
        return None;
    }
    let mut rewritten = format!("/p/{token}{path}");
    if let Some(query) = parsed.query() {
        rewritten.push('?');
        rewritten.push_str(query);
    }
    if let Some(fragment) = parsed.fragment() {
        rewritten.push('#');
        rewritten.push_str(fragment);
    }
    Some(rewritten)
}
