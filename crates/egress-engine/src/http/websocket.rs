use std::fmt::Write as _;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use bytes::Bytes;
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body_util::{BodyExt, Full};
use hyper_util::rt::TokioIo;
use ring::digest::{Context as DigestContext, SHA1_FOR_LEGACY_USE_ONLY};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::redact::strip_hop_by_hop_headers;
use super::upstream_proxy::{UpstreamDialSpec, dial_upstream, format_authority};
use super::websocket_frames::{relay_ws_inspected, relay_ws_raw};
use crate::EgressError;
use crate::inject::ResponseScrubber;

const WS_GUID: &[u8] = b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const MAX_UPGRADE_HEADER_BYTES: usize = 32 * 1024;
const WS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);

/// Active security filters applied to a WebSocket upgrade and its relayed frames.
pub struct WebSocketSecurity {
    pub forbidden_placeholders: Vec<(String, Zeroizing<Vec<u8>>)>,
    pub scrubber: Option<ResponseScrubber>,
}

/// Returns true if an incoming HTTP request is a valid RFC 6455 WebSocket upgrade request.
pub fn is_websocket_upgrade_request(method: &Method, headers: &HeaderMap) -> bool {
    if method != Method::GET {
        return false;
    }
    let has_upgrade = headers
        .get(http::header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let has_conn = headers
        .get_all(http::header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .any(|v| {
            v.split(',')
                .any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
        });
    has_upgrade && has_conn
}

/// Validates RFC 6455 client headers and returns the expected `Sec-WebSocket-Accept` value.
pub fn validate_websocket_handshake(headers: &HeaderMap) -> Result<(String, String), EgressError> {
    let version = headers
        .get("sec-websocket-version")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if version != "13" {
        return Err(EgressError::InvalidRequest(
            "WebSocket requires sec-websocket-version: 13".into(),
        ));
    }
    let key = headers
        .get("sec-websocket-key")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| EgressError::InvalidRequest("missing sec-websocket-key".into()))?;
    let decoded = STANDARD
        .decode(key.trim())
        .map_err(|_| EgressError::InvalidRequest("invalid base64 sec-websocket-key".into()))?;
    if decoded.len() != 16 {
        return Err(EgressError::InvalidRequest(
            "sec-websocket-key must decode to 16 bytes".into(),
        ));
    }
    let accept = compute_websocket_accept(key.trim());
    Ok((key.trim().to_owned(), accept))
}

/// Computes `base64(SHA-1(key + GUID))` per RFC 6455 using `ring`.
pub fn compute_websocket_accept(key: &str) -> String {
    let mut ctx = DigestContext::new(&SHA1_FOR_LEGACY_USE_ONLY);
    ctx.update(key.as_bytes());
    ctx.update(WS_GUID);
    STANDARD.encode(ctx.finish().as_ref())
}

/// Performs an authenticated WebSocket upgrade against upstream and spawns bidirectional relay.
#[allow(clippy::too_many_lines)]
pub async fn handle_websocket_upgrade(
    req: Request<hyper::body::Incoming>,
    dial_spec: UpstreamDialSpec<'_>,
    canonical_path: &str,
    query: Option<&str>,
    mut upstream_headers: HeaderMap,
    security: WebSocketSecurity,
    on_complete: impl FnOnce(u16, u64, u64, u64, bool, Option<String>) + Send + 'static,
) -> Result<Response<http_body_util::combinators::BoxBody<Bytes, EgressError>>, EgressError> {
    let (_key, expected_accept) = validate_websocket_handshake(&upstream_headers)?;
    let started = Instant::now();
    let mut upstream = dial_upstream(&dial_spec).await?;

    strip_hop_by_hop_headers(&mut upstream_headers, true);
    let authority = format_authority(dial_spec.target_host, dial_spec.target_port);
    let path_and_query = match query {
        Some(q) if !q.is_empty() => format!("{canonical_path}?{q}"),
        _ => canonical_path.to_owned(),
    };

    let mut raw_req = Zeroizing::new(format!(
        "GET {path_and_query} HTTP/1.1\r\nHost: {authority}\r\n"
    ));
    for (name, value) in &upstream_headers {
        if name == http::header::HOST {
            continue;
        }
        if let Ok(val_str) = value.to_str() {
            let _ = write!(raw_req, "{name}: {val_str}\r\n");
        }
    }
    raw_req.push_str("\r\n");
    tokio::time::timeout(WS_HANDSHAKE_TIMEOUT, async {
        upstream.write_all(raw_req.as_bytes()).await?;
        upstream.flush().await
    })
    .await
    .map_err(|_| EgressError::Upstream("WebSocket handshake write timed out".into()))?
    .map_err(|err| EgressError::Upstream(format!("WebSocket handshake write failed: {err}")))?;

    let (status, mut resp_headers, leftover) =
        tokio::time::timeout(WS_HANDSHAKE_TIMEOUT, read_upgrade_response(&mut upstream))
            .await
            .map_err(|_| EgressError::Upstream("WebSocket upgrade response timed out".into()))??;

    let mut header_scrubbed = false;
    if let Some(ref scrubber) = security.scrubber {
        header_scrubbed = scrubber.scrub_header_map(&mut resp_headers);
    }

    if status != StatusCode::SWITCHING_PROTOCOLS {
        on_complete(
            status.as_u16(),
            0,
            0,
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            header_scrubbed,
            None,
        );
        let mut resp = Response::builder().status(status);
        for (k, v) in &resp_headers {
            resp = resp.header(k, v);
        }
        let body = Full::new(Bytes::new()).map_err(|e| match e {}).boxed();
        return resp
            .body(body)
            .map_err(|err| EgressError::Upstream(err.to_string()));
    }

    let got_accept = resp_headers
        .get("sec-websocket-accept")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if got_accept != expected_accept {
        return Err(EgressError::Upstream(
            "upstream WebSocket sec-websocket-accept mismatch".into(),
        ));
    }

    let mut client_resp = Response::builder().status(StatusCode::SWITCHING_PROTOCOLS);
    for (k, v) in &resp_headers {
        client_resp = client_resp.header(k, v);
    }
    let body = Full::new(Bytes::new()).map_err(|e| match e {}).boxed();
    let response = client_resp
        .body(body)
        .map_err(|err| EgressError::Upstream(err.to_string()))?;

    let needs_frame_inspection =
        !security.forbidden_placeholders.is_empty() || security.scrubber.is_some();
    tokio::spawn(async move {
        let Ok(upgraded) = hyper::upgrade::on(req).await else {
            return;
        };
        let mut client_io = TokioIo::new(upgraded);
        let res = if needs_frame_inspection {
            relay_ws_inspected(
                client_io,
                upstream,
                leftover,
                security.forbidden_placeholders,
                security.scrubber,
            )
            .await
        } else {
            let mut extra_rx = 0_u64;
            if !leftover.is_empty() {
                if client_io.write_all(&leftover).await.is_err() {
                    on_complete(
                        101,
                        0,
                        0,
                        u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                        header_scrubbed,
                        None,
                    );
                    return;
                }
                extra_rx = leftover.len() as u64;
            }
            let mut raw = relay_ws_raw(&mut client_io, &mut upstream).await;
            raw.bytes_received = raw.bytes_received.saturating_add(extra_rx);
            raw
        };
        on_complete(
            101,
            res.bytes_sent,
            res.bytes_received,
            u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            header_scrubbed || res.scrubbed,
            res.leaked_slot,
        );
    });

    Ok(response)
}

async fn read_upgrade_response(
    upstream: &mut (impl tokio::io::AsyncRead + Unpin),
) -> Result<(StatusCode, HeaderMap, Vec<u8>), EgressError> {
    let mut buf = Vec::with_capacity(1024);
    let mut tmp = [0_u8; 1024];
    let header_end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= MAX_UPGRADE_HEADER_BYTES {
            return Err(EgressError::Upstream(
                "WebSocket upgrade response headers exceed 32 KiB".into(),
            ));
        }
        let n = upstream
            .read(&mut tmp)
            .await
            .map_err(|err| EgressError::Upstream(format!("WebSocket reply read failed: {err}")))?;
        if n == 0 {
            return Err(EgressError::Upstream(
                "upstream closed during WebSocket handshake".into(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let mut parsed_headers = [httparse::EMPTY_HEADER; 64];
    let mut resp = httparse::Response::new(&mut parsed_headers);
    let _ = resp
        .parse(&buf[..header_end])
        .map_err(|_| EgressError::Upstream("invalid WebSocket HTTP response".into()))?;
    let status = StatusCode::from_u16(resp.code.unwrap_or(502)).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut map = HeaderMap::new();
    for h in resp.headers {
        if let (Ok(name), Ok(val)) = (
            http::header::HeaderName::from_bytes(h.name.as_bytes()),
            HeaderValue::from_bytes(h.value),
        ) {
            map.append(name, val);
        }
    }
    Ok((status, map, buf[header_end..].to_vec()))
}
