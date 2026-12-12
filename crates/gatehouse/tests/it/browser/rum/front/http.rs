use super::super::{super::model::Result, model::Exchange};
use futures_util::StreamExt;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{CONTENT_LENGTH, HOST, TRANSFER_ENCODING},
};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Mutex, OnceLock},
};

use super::{INTAKE, State};

fn response(
    status: StatusCode,
    body: Vec<u8>,
    headers: impl IntoIterator<Item = (hyper::header::HeaderName, hyper::header::HeaderValue)>,
) -> Result<Response<Full<Bytes>>> {
    let mut response = Response::builder().status(status);
    for (name, value) in headers {
        if !matches!(
            name.as_str(),
            "connection" | "transfer-encoding" | "content-length"
        ) {
            response = response.header(name, value);
        }
    }
    Ok(response
        .header(CONTENT_LENGTH, body.len())
        .body(Full::new(Bytes::from(body)))?)
}
pub(super) async fn handle(
    request: Request<Incoming>,
    backend: u16,
    client: &reqwest::Client,
    authority: &OnceLock<String>,
    state: &Mutex<State>,
    assets: &BTreeMap<String, Vec<u8>>,
) -> Result<Response<Full<Bytes>>> {
    if request.headers().get_all(HOST).iter().count() != 1
        || request
            .headers()
            .get(HOST)
            .and_then(|value| value.to_str().ok())
            != authority.get().map(String::as_str)
        || request.headers().contains_key(TRANSFER_ENCODING)
    {
        return Err("exact loopback authority and explicit body size required".into());
    }
    let length = request
        .headers()
        .get_all(CONTENT_LENGTH)
        .iter()
        .collect::<Vec<_>>();
    let size = match length.as_slice() {
        [] => 0,
        [value] => {
            let value = value.to_str()?;
            if value.is_empty() || value.len() > 7 || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err("bounded explicit request length required".into());
            }
            value.parse::<usize>()?
        }
        _ => return Err("one explicit request size required".into()),
    };
    if size > 1024 * 1024
        || request.uri().scheme().is_some()
        || request.uri().authority().is_some()
        || !request.uri().path().starts_with('/')
        || request.uri().path().starts_with("//")
        || !matches!(request.method().as_str(), "GET" | "POST" | "HEAD")
    {
        return Err("bounded relative fixture request required".into());
    }
    let (parts, body) = request.into_parts();
    let body = Limited::new(body, 1024 * 1024).collect().await?.to_bytes();
    if body.len() != size {
        return Err("complete bounded request required".into());
    }
    let path = parts.uri.path();
    if let Some(name) = path.strip_prefix("/__rust_bridge/") {
        if parts.method != hyper::Method::GET || parts.uri.query().is_some() {
            return Err("fixed diagnostic asset required".into());
        }
        let body = assets
            .get(name)
            .ok_or("undeclared diagnostic asset")?
            .clone();
        let mime = match Path::new(name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
        {
            Some("wasm") => "application/wasm",
            Some("html") => "text/html",
            _ => "text/javascript",
        };
        return Ok(Response::builder()
            .status(200)
            .header("Content-Type", mime)
            .header("Cache-Control", "no-store")
            .header(CONTENT_LENGTH, body.len())
            .body(Full::new(Bytes::from(body)))?);
    }
    if path == INTAKE {
        let query = url::form_urlencoded::parse(parts.uri.query().unwrap_or_default().as_bytes())
            .filter(|(key, _)| key == "o2-api-key")
            .map(|(_, value)| value.into_owned())
            .collect::<Vec<_>>();
        if parts.method != hyper::Method::POST || query != ["fixture-token"] || body.is_empty() {
            return Err("actual fixture SDK intake required".into());
        }
        let events = body
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(super::super::json::decode)
            .collect::<std::result::Result<Vec<Value>, _>>()?;
        if events.is_empty()
            || events
                .iter()
                .any(|event| !event.is_object() || !event["type"].is_string())
        {
            return Err("SDK NDJSON events required".into());
        }
        let mut state = state.lock().map_err(|_| "RUM front state poisoned")?;
        if state.bytes + body.len() > 4 * 1024 * 1024 || state.events.len() + events.len() > 2048 {
            return Err("SDK intake exceeds total bound".into());
        }
        state.bytes += body.len();
        state.events.extend(events);
        return response(StatusCode::ACCEPTED, Vec::new(), []);
    }
    if path == "/otlp/v1/traces" {
        let mut state = state.lock().map_err(|_| "RUM front state poisoned")?;
        state.otlp_requests = state.otlp_requests.saturating_add(1).min(65_535);
        return response(StatusCode::INTERNAL_SERVER_ERROR, Vec::new(), []);
    }
    {
        let mut state = state.lock().map_err(|_| "RUM front state poisoned")?;
        if let Some(cookie) = parts
            .headers
            .get("Cookie")
            .and_then(|value| value.to_str().ok())
        {
            for token in cookie
                .split(';')
                .filter_map(|part| part.trim().strip_prefix("gh_session="))
            {
                if token.len() == 64
                    && token
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    state.credentials.insert(token.to_owned());
                }
            }
        }
        if let Some(csrf) = parts.headers.get("X-CSRF-Token") {
            state.credentials.insert(csrf.to_str()?.to_owned());
        }
        if state.credentials.len() > 128 {
            return Err("fixture credential observation count exceeds bound".into());
        }
    }
    let mut forward = client
        .request(
            parts.method,
            format!("http://127.0.0.1:{backend}{}", parts.uri),
        )
        .body(body);
    for (name, value) in &parts.headers {
        if !matches!(
            name.as_str(),
            "connection" | "transfer-encoding" | "content-length"
        ) {
            forward = forward.header(name, value);
        }
    }
    let upstream = forward.send().await?;
    let status = upstream.status();
    let headers = upstream.headers().clone();
    let mut stream = upstream.bytes_stream();
    let mut content = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if content.len() + chunk.len() > 16 * 1024 * 1024 {
            return Err("backend response exceeds bound".into());
        }
        content.extend_from_slice(&chunk);
    }
    if path.starts_with("/api/v1/sessions/") {
        let mut state = state.lock().map_err(|_| "RUM front state poisoned")?;
        if state.exchanges.len() >= 128 {
            return Err("API observation count exceeds bound".into());
        }
        state.exchanges.push(Exchange {
            path: path.to_owned(),
            status: status.as_u16(),
            request: parts
                .headers
                .get("traceparent")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
            response: headers
                .get("traceparent")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned),
        });
    }
    response(
        status,
        content,
        headers
            .iter()
            .map(|(name, value)| (name.clone(), value.clone())),
    )
}
