use crate::NetworkError;
use bytes::Bytes;
use futures_util::{StreamExt, TryStreamExt, stream};
use http::header::{
    CONNECTION, CONTENT_LENGTH, HOST, HeaderName, PROXY_AUTHENTICATE, TRANSFER_ENCODING,
};
use http::{HeaderMap, HeaderValue, Method, Request, Response, StatusCode};
use http_body::Body as HttpBody;
use http_body_util::{BodyExt, Empty, Full, StreamBody, combinators::UnsyncBoxBody};
use hyper::body::{Frame, Incoming};
use std::collections::BTreeSet;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

const UPSTREAM_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const UPSTREAM_HEADER_TIMEOUT: Duration = Duration::from_mins(1);
const UPSTREAM_CHUNK_IDLE_TIMEOUT: Duration = Duration::from_mins(5);
const MAX_HEADER_COUNT: usize = 64;
const MAX_HEADER_BYTES: usize = 16_384;

pub(super) type ProxyBody = UnsyncBoxBody<Bytes, io::Error>;

pub(super) struct ForwardTarget {
    pub(super) scheme: &'static str,
    pub(super) host: String,
    pub(super) port: u16,
    pub(super) dial_port: u16,
    pub(super) path_and_query: String,
    pub(super) addresses: Vec<IpAddr>,
}

pub(super) fn empty_body() -> ProxyBody {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed_unsync()
}

pub(super) fn text_response(
    status: StatusCode,
    message: &'static str,
    close: bool,
) -> Response<ProxyBody> {
    let mut builder = Response::builder().status(status);
    if close {
        builder = builder.header(CONNECTION, "close");
    }
    builder
        .body(
            Full::new(Bytes::from_static(message.as_bytes()))
                .map_err(|never| match never {})
                .boxed_unsync(),
        )
        .expect("static response must be valid")
}

pub(super) fn proxy_auth_required() -> Response<ProxyBody> {
    Response::builder()
        .status(StatusCode::PROXY_AUTHENTICATION_REQUIRED)
        .header(PROXY_AUTHENTICATE, "Basic realm=\"session\"")
        .header(CONNECTION, "close")
        .body(empty_body())
        .expect("407 response must be valid")
}

/// Forwards an HTTP/1.1 request with full request/response streaming (including SSE).
pub(super) async fn forward_streaming(
    req: Request<Incoming>,
    target: ForwardTarget,
    upstream_roots: &[reqwest::Certificate],
    close_after: bool,
) -> Result<Response<ProxyBody>, NetworkError> {
    ensure_path_and_query(&target.path_and_query)?;
    let (mut parts, body) = req.into_parts();
    ensure_header_bounds(&parts.headers)?;
    let is_empty_body = is_empty_request_body(&parts.method, &parts.headers, &body);
    strip_hop_by_hop(&mut parts.headers);
    parts.headers.remove(HOST);

    let url = build_destination_url(&target)?;
    let sockets: Vec<SocketAddr> = target
        .addresses
        .iter()
        .map(|ip| SocketAddr::new(*ip, target.dial_port))
        .collect();
    // Omit ClientBuilder::timeout so long-lived SSE streams are never killed by total duration.
    let mut builder = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(UPSTREAM_CONNECT_TIMEOUT)
        .resolve_to_addrs(&target.host, &sockets);
    for certificate in upstream_roots {
        builder = builder.add_root_certificate(certificate.clone());
    }
    let client = builder.build().map_err(NetworkError::Http)?;
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes())
        .map_err(|_| NetworkError::Invalid("invalid HTTP method".into()))?;
    let mut outgoing = client.request(method, url);
    for (name, value) in &parts.headers {
        outgoing = outgoing.header(name.as_str(), value.as_bytes());
    }
    if is_empty_body {
        outgoing = outgoing.body(reqwest::Body::default());
    } else {
        let data_stream = body
            .into_data_stream()
            .map_err(|error| io::Error::other(error.to_string()));
        outgoing = outgoing.body(reqwest::Body::wrap_stream(data_stream));
    }

    let upstream = tokio::time::timeout(UPSTREAM_HEADER_TIMEOUT, outgoing.send())
        .await
        .map_err(|_| NetworkError::Timeout)?
        .map_err(NetworkError::Http)?;

    let status =
        StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    let mut response_headers = convert_reqwest_headers(upstream.headers());
    strip_hop_by_hop(&mut response_headers);
    if close_after {
        response_headers.insert(CONNECTION, HeaderValue::from_static("close"));
    }

    let chunks = stream::unfold(upstream, |mut resp| async move {
        match tokio::time::timeout(UPSTREAM_CHUNK_IDLE_TIMEOUT, resp.chunk()).await {
            Ok(Ok(Some(chunk))) => Some((Ok(Frame::data(chunk)), resp)),
            Ok(Ok(None)) => None,
            Ok(Err(error)) => Some((Err(io::Error::other(error)), resp)),
            Err(_) => {
                let err = io::Error::new(io::ErrorKind::TimedOut, "upstream stream idle timeout");
                Some((Err(err), resp))
            }
        }
    });
    let mut response = Response::builder()
        .status(status)
        .body(BodyExt::boxed_unsync(StreamBody::new(chunks.boxed())))
        .map_err(|_| NetworkError::Invalid("failed to build proxy response".into()))?;
    *response.headers_mut() = response_headers;
    Ok(response)
}

fn is_empty_request_body(method: &Method, headers: &HeaderMap, body: &Incoming) -> bool {
    if headers.contains_key(TRANSFER_ENCODING) {
        return false;
    }
    if body.is_end_stream() {
        return true;
    }
    let content_length = headers
        .get(CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .map(str::trim);
    content_length == Some("0")
        || (matches!(
            *method,
            Method::GET | Method::HEAD | Method::DELETE | Method::OPTIONS
        ) && content_length.is_none())
}

pub(super) fn strip_hop_by_hop(headers: &mut HeaderMap) {
    let mut nominated = BTreeSet::new();
    for value in headers.get_all(CONNECTION) {
        if let Ok(text) = value.to_str() {
            for token in text.split(',') {
                let name = token.trim().to_ascii_lowercase();
                if !name.is_empty() {
                    nominated.insert(name);
                }
            }
        }
    }
    for static_name in [
        "connection",
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "proxy-connection",
        "te",
        "trailer",
        "transfer-encoding",
        "upgrade",
    ] {
        headers.remove(static_name);
    }
    for dynamic_name in nominated {
        if let Ok(header_name) = HeaderName::from_bytes(dynamic_name.as_bytes()) {
            headers.remove(header_name);
        }
    }
}

fn convert_reqwest_headers(source: &reqwest::header::HeaderMap) -> HeaderMap {
    let mut headers = HeaderMap::with_capacity(source.len());
    for (name, value) in source {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_str().as_bytes()),
            HeaderValue::from_bytes(value.as_bytes()),
        ) {
            headers.append(name, value);
        }
    }
    headers
}

fn ensure_header_bounds(headers: &HeaderMap) -> Result<(), NetworkError> {
    if headers.len() > MAX_HEADER_COUNT {
        return Err(NetworkError::Capacity);
    }
    let total_bytes: usize = headers
        .iter()
        .map(|(name, value)| name.as_str().len() + value.len())
        .sum();
    if total_bytes > MAX_HEADER_BYTES {
        return Err(NetworkError::Capacity);
    }
    Ok(())
}

fn ensure_path_and_query(path: &str) -> Result<(), NetworkError> {
    if !path.starts_with('/')
        || path.starts_with("//")
        || path.contains(['\\', '#'])
        || path.len() > 8_192
    {
        return Err(NetworkError::Invalid("invalid HTTP path".into()));
    }
    Ok(())
}

fn build_destination_url(target: &ForwardTarget) -> Result<url::Url, NetworkError> {
    let host = if target.host.contains(':') {
        format!("[{}]", target.host)
    } else {
        target.host.clone()
    };
    let url = url::Url::parse(&format!(
        "{}://{host}:{}{}",
        target.scheme, target.port, target.path_and_query
    ))
    .map_err(|_| NetworkError::Invalid("invalid HTTP target URL".into()))?;
    let is_same_host = match url.host() {
        Some(url::Host::Domain(domain)) => domain == target.host,
        Some(url::Host::Ipv4(ip)) => target.host.parse::<IpAddr>().ok() == Some(ip.into()),
        Some(url::Host::Ipv6(ip)) => target.host.parse::<IpAddr>().ok() == Some(ip.into()),
        None => false,
    };
    if !is_same_host {
        return Err(NetworkError::Denied);
    }
    Ok(url)
}
