use super::{
    super::model::Result,
    collector::{HEADER, State},
    otlp,
};
use axum::http::uri::PathAndQuery;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Request, Response,
    body::{Bytes, Incoming},
    header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HOST, TRANSFER_ENCODING},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::{Mutex, OnceLock},
};

fn is_unique_header(
    request: &Request<Incoming>,
    name: hyper::header::HeaderName,
    expected: &str,
) -> bool {
    let mut values = request.headers().get_all(name).iter();
    matches!((values.next(),values.next()),(Some(value),None) if value==expected)
}
pub(super) async fn receive(
    request: Request<Incoming>,
    authority: &OnceLock<String>,
    state: &Mutex<State>,
    source: Option<&str>,
    version: &str,
) -> Result<Response<Full<Bytes>>> {
    if request.method() != hyper::Method::POST
        || request.uri().path_and_query().map(PathAndQuery::as_str) != Some("/v1/traces")
        || !is_unique_header(&request, AUTHORIZATION, HEADER)
        || !is_unique_header(&request, CONTENT_TYPE, "application/x-protobuf")
        || !is_unique_header(
            &request,
            HOST,
            authority.get().ok_or("collector authority missing")?,
        )
        || [
            TRANSFER_ENCODING,
            hyper::header::COOKIE,
            hyper::header::PROXY_AUTHORIZATION,
            hyper::header::HeaderName::from_static("x-csrf-token"),
        ]
        .iter()
        .any(|name| request.headers().contains_key(name))
    {
        return Err("exact owned OTLP request required".into());
    }
    let values = request
        .headers()
        .get_all(CONTENT_LENGTH)
        .iter()
        .collect::<Vec<_>>();
    let [length] = values.as_slice() else {
        return Err("one explicit OTLP length required".into());
    };
    let text = length.to_str()?;
    if text.is_empty() || text.len() > 7 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err("bounded explicit OTLP length required".into());
    }
    let length = text.parse::<usize>()?;
    if length == 0 || length > 1024 * 1024 {
        return Err("bounded OTLP request required".into());
    }
    let body = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        Limited::new(request.into_body(), 1024 * 1024).collect(),
    )
    .await??
    .to_bytes();
    if body.len() != length
        || super::model::CANARIES.iter().any(|value| {
            body.windows(value.len())
                .any(|block| block == value.as_bytes())
        })
    {
        return Err("private or incomplete OTLP body".into());
    }
    let spans = otlp::decode(&body, &otlp::Resource { source, version })?;
    let mut state = state.lock().map_err(|_| "OTLP receiver state poisoned")?;
    let identities: BTreeSet<_> = state
        .spans
        .iter()
        .map(|span| (span.trace_id.clone(), span.span_id.clone()))
        .collect();
    if state.bytes + body.len() > 4 * 1024 * 1024
        || state.spans.len() + spans.len() > 512
        || state.bodies.len() == 64
        || spans
            .iter()
            .any(|span| identities.contains(&(span.trace_id.clone(), span.span_id.clone())))
    {
        return Err("collector total or duplicate span bound exceeded".into());
    }
    state.bytes += body.len();
    state.spans.extend(spans);
    state.bodies.push(format!("{:x}", Sha256::digest(body)));
    Ok(Response::builder()
        .status(200)
        .header(CONTENT_TYPE, "application/x-protobuf")
        .header(CONTENT_LENGTH, 0)
        .body(Full::new(Bytes::new()))?)
}
