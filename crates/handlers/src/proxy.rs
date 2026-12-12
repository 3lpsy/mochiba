use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
};
use hyper_util::rt::TokioIo;
use mochiba_editor::EditorStreams;
use mochiba_state::{Gatehouse, ServerError};

pub async fn proxy(
    State(server): State<Gatehouse>,
    mut request: Request,
) -> Result<Response, ServerError> {
    let expected = server.editor_origin().ok_or(ServerError::Unavailable)?;
    let origin = url::Url::parse(expected).map_err(|_| ServerError::Invalid)?;
    let authority = origin[url::Position::BeforeHost..url::Position::AfterPort].to_owned();
    if request
        .headers()
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        != Some(authority.as_str())
        || request
            .headers()
            .get(header::ORIGIN)
            .is_some_and(|v| v.to_str().ok() != Some(expected))
    {
        return Err(ServerError::Forbidden);
    }
    let path = request.uri().path().to_owned();
    let rest = path.strip_prefix("/e/").ok_or(ServerError::NotFound)?;
    let (token, suffix) = rest.split_once('/').ok_or(ServerError::NotFound)?;
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ServerError::Unauthenticated);
    }
    let lease = server
        .editors
        .lock()
        .await
        .leases
        .get(&mochiba_state::service::digest(token.as_bytes()))
        .cloned()
        .ok_or(ServerError::Unauthenticated)?;
    let stream = server.editor_stream(lease).await?;
    let uri = format!(
        "/{suffix}{}",
        request
            .uri()
            .query()
            .map_or_else(String::new, |q| format!("?{q}"))
    );
    *request.uri_mut() = uri.parse().map_err(|_| ServerError::Invalid)?;
    let is_upgrade = request
        .headers()
        .get(header::UPGRADE)
        .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let upgrade = is_upgrade.then(|| hyper::upgrade::on(&mut request));
    request_headers(request.headers_mut(), &authority, origin.scheme())?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| ServerError::Unavailable)?;
    server.http.spawn(async move {
        let _ = connection.with_upgrades().await;
    })?;
    let mut response = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        sender.send_request(request),
    )
    .await
    .map_err(|_| ServerError::Unavailable)?
    .map_err(|_| ServerError::Unavailable)?;
    if response.status() == StatusCode::SWITCHING_PROTOCOLS {
        let downstream = upgrade.ok_or(ServerError::Invalid)?;
        let upstream = hyper::upgrade::on(&mut response);
        server.http.spawn(async move {
            if let (Ok(browser), Ok(editor)) = tokio::join!(downstream, upstream) {
                let _ = tokio::io::copy_bidirectional(
                    &mut TokioIo::new(browser),
                    &mut TokioIo::new(editor),
                )
                .await;
            }
        })?;
    }
    response_headers(response.headers_mut(), &server, token)?;
    Ok(response.map(Body::new))
}

fn request_headers(
    headers: &mut axum::http::HeaderMap,
    authority: &str,
    scheme: &str,
) -> Result<(), ServerError> {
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
    ] {
        headers.remove(name);
    }
    headers.insert(
        "x-forwarded-host",
        HeaderValue::from_str(authority).map_err(|_| ServerError::Invalid)?,
    );
    headers.insert(
        "x-forwarded-proto",
        HeaderValue::from_str(scheme).map_err(|_| ServerError::Invalid)?,
    );
    Ok(())
}

fn response_headers(
    headers: &mut axum::http::HeaderMap,
    server: &Gatehouse,
    token: &str,
) -> Result<(), ServerError> {
    for name in [
        "set-cookie",
        "x-frame-options",
        "access-control-allow-origin",
        "access-control-allow-credentials",
        "service-worker-allowed",
    ] {
        headers.remove(name);
    }
    headers.insert("referrer-policy", HeaderValue::from_static("no-referrer"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "service-worker-allowed",
        HeaderValue::from_str(&format!("/e/{token}/")).map_err(|_| ServerError::Invalid)?,
    );
    let frame = HeaderValue::from_str(&format!(
        "frame-ancestors 'self' {}",
        server.browser_origin().ok_or(ServerError::Invalid)?
    ))
    .map_err(|_| ServerError::Invalid)?;
    headers.append(header::CONTENT_SECURITY_POLICY, frame);
    if let Some(location) = headers
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .filter(|v| v.starts_with('/') && !v.starts_with("//"))
    {
        let location = HeaderValue::from_str(&format!("/e/{token}{location}"))
            .map_err(|_| ServerError::Invalid)?;
        headers.insert(header::LOCATION, location);
    }
    Ok(())
}
