use super::headers::{
    MAX_PREVIEW_BODY_BYTES, ensure_preview_request_headers, preview_origin_parts, request_headers,
    response_headers, split_preview_path,
};
use axum::{
    body::Body,
    extract::{Request, State},
    http::{StatusCode, header},
    response::Response,
};
use http_body_util::{BodyExt as _, LengthLimitError, Limited};
use hyper_util::rt::TokioIo;
use mochiba_preview::PreviewStreams as _;
use mochiba_state::{Gatehouse, ServerError};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

pub async fn proxy(
    State(server): State<Gatehouse>,
    mut request: Request,
) -> Result<Response, ServerError> {
    let (expected, origin, authority) = preview_origin_parts(&server)?;
    ensure_preview_request_headers(request.headers(), &authority, expected)?;
    let (token, suffix) = split_preview_path(request.uri().path())?;
    let lease = server
        .previews
        .lock()
        .await
        .leases
        .get(&mochiba_state::service::digest(token.as_bytes()))
        .cloned()
        .ok_or(ServerError::Unauthenticated)?;
    let lease_port = lease.port;
    let stream = server.preview_stream(lease).await?;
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
    request_headers(
        request.headers_mut(),
        &authority,
        origin.scheme(),
        lease_port,
        is_upgrade,
    )?;

    // Enforce a hard 16 MiB streaming request body limit even for chunked transfer encoding.
    let limit_tripped = Arc::new(AtomicBool::new(false));
    let tripped = Arc::clone(&limit_tripped);
    let (parts, body) = request.into_parts();
    let limited_body = Body::new(Limited::new(body, MAX_PREVIEW_BODY_BYTES).map_err(
        move |error: Box<dyn std::error::Error + Send + Sync + 'static>| {
            if error.is::<LengthLimitError>() {
                tripped.store(true, Ordering::SeqCst);
            }
            error
        },
    ));
    let upstream_request = axum::http::Request::from_parts(parts, limited_body);

    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|_| ServerError::Unavailable)?;
    server.http.spawn(async move {
        let _ = connection.with_upgrades().await;
    })?;
    let sent = tokio::time::timeout(
        std::time::Duration::from_secs(45),
        sender.send_request(upstream_request),
    )
    .await;
    if limit_tripped.load(Ordering::SeqCst) {
        return Err(ServerError::PayloadTooLarge);
    }
    let mut response = sent.map_err(|_| ServerError::Unavailable)?.map_err(|_| {
        if limit_tripped.load(Ordering::SeqCst) {
            ServerError::PayloadTooLarge
        } else {
            ServerError::Unavailable
        }
    })?;
    let is_switching_protocols = response.status() == StatusCode::SWITCHING_PROTOCOLS;
    if is_switching_protocols {
        let downstream = upgrade.ok_or(ServerError::Invalid)?;
        let upstream = hyper::upgrade::on(&mut response);
        server.http.spawn(async move {
            if let (Ok(browser), Ok(preview)) = tokio::join!(downstream, upstream) {
                let _ = tokio::io::copy_bidirectional(
                    &mut TokioIo::new(browser),
                    &mut TokioIo::new(preview),
                )
                .await;
            }
        })?;
    }
    response_headers(
        response.headers_mut(),
        &server,
        &token,
        lease_port,
        is_switching_protocols,
    )?;
    Ok(response.map(Body::new))
}
