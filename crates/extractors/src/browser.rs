use axum::http::{HeaderMap, header};
use mochiba_state::{Gatehouse, ServerError};
pub fn csrf(token: &str) -> String {
    mochiba_state::service::digest(format!("gatehouse-browser-csrf:{token}").as_bytes())
}
// The error is the log reason, so a missing token and a wrong one point at the CSRF header.
pub fn ensure_csrf(headers: &HeaderMap, token: &str) -> Result<(), &'static str> {
    let supplied = headers
        .get("x-csrf-token")
        .and_then(|v| v.to_str().ok())
        .ok_or("missing_csrf_token")?;
    if !bool::from(subtle::ConstantTimeEq::ct_eq(
        supplied.as_bytes(),
        csrf(token).as_bytes(),
    )) {
        return Err("csrf_mismatch");
    }
    Ok(())
}
fn is_loopback(headers: &HeaderMap) -> bool {
    host_url(headers)
        .is_ok_and(|url| matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]")))
}
fn host_url(headers: &HeaderMap) -> Result<url::Url, ServerError> {
    let host = headers
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| reject("invalid_or_missing_origin_or_host"))?;
    let url = url::Url::parse(&format!("https://{host}"))
        .map_err(|_| reject("invalid_or_missing_origin_or_host"))?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(reject("malformed_host"));
    }
    Ok(url)
}
pub fn ensure_origin(server: &Gatehouse, headers: &HeaderMap) -> Result<(), ServerError> {
    let origin = headers
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| reject("invalid_or_missing_origin_or_host"))?;
    let actual =
        url::Url::parse(origin).map_err(|_| reject("invalid_or_missing_origin_or_host"))?;
    let mut expected = match server.browser_origin() {
        Some(origin) => {
            url::Url::parse(origin).map_err(|_| reject("invalid_or_missing_origin_or_host"))?
        }
        None => host_url(headers)?,
    };
    if server.browser_origin().is_none() && actual.scheme() == "http" && is_loopback(headers) {
        expected
            .set_scheme("http")
            .map_err(|()| reject("invalid_or_missing_origin_or_host"))?;
    }
    if actual.origin() != expected.origin()
        || actual.path() != "/"
        || actual.query().is_some()
        || actual.fragment().is_some()
    {
        tracing::warn!(target: "gatehouse_server::http::browser::security", reason = "origin_mismatch", expected_origin = %expected.origin().ascii_serialization(), "browser request rejected; open the configured browser origin");
        return Err(ServerError::Forbidden);
    }
    Ok(())
}
pub fn is_secure_cookie(server: &Gatehouse, headers: &HeaderMap) -> bool {
    server.browser_origin().map_or_else(
        || !is_loopback(headers),
        |origin| origin.starts_with("https://"),
    )
}

pub fn reject(reason: &'static str) -> ServerError {
    tracing::warn!(target: "gatehouse_server::http::browser::security", reason, "browser request rejected");
    ServerError::Forbidden
}
