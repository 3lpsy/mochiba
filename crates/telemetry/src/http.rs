use std::net::SocketAddr;

use axum::{
    extract::{ConnectInfo, MatchedPath, Request, State},
    middleware::Next,
    response::Response,
};
use gatehouse_trace_context::SCOPE;
use opentelemetry::context::FutureExt;
use opentelemetry::{
    Context, KeyValue, global,
    propagation::TextMapPropagator,
    trace::{SpanKind, Status, TraceContextExt, Tracer},
};

/// The server span of one request.
pub const REQUEST_SPAN: &str = "http.request.handle";

/// One server span per request when tracing is on, answered with the span's own `traceparent`.
/// A valid incoming `traceparent` is continued only from the TLS front on loopback, so a browser
/// cannot choose the trace a request joins. The route is the template, never the path.
pub async fn trace_request(State(enabled): State<bool>, request: Request, next: Next) -> Response {
    // The probes are asked every few seconds and say nothing a trace needs.
    if !enabled || matches!(request.uri().path(), "/health" | "/ready") {
        return next.run(request).await;
    }
    let method = match request.method().as_str() {
        value @ ("GET" | "POST" | "PUT" | "PATCH" | "DELETE" | "HEAD" | "OPTIONS") => value,
        _ => "OTHER",
    }
    .to_owned();
    let route = request
        .extensions()
        .get::<MatchedPath>()
        .map(MatchedPath::as_str)
        .filter(|value| {
            value.len() <= 256
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"/_-.:{}*".contains(&byte))
        })
        .unwrap_or("unmatched")
        .to_owned();
    let tracer = global::tracer(SCOPE);
    let span = tracer
        .span_builder(REQUEST_SPAN)
        .with_kind(SpanKind::Server)
        .with_attributes([
            KeyValue::new("http.request.method", method),
            KeyValue::new("http.route", route),
        ])
        .start_with_context(&tracer, &trusted_parent(&request));
    let context = Context::new().with_span(span);
    let completion = RequestCompletion::new(context.clone());
    let response = next.run(request).with_context(context.clone()).await;
    let span = context.span();
    span.set_attribute(KeyValue::new(
        "http.response.status_code",
        i64::from(response.status().as_u16()),
    ));
    if response.status().is_server_error() {
        span.set_attribute(KeyValue::new("error.type", "http.server_error"));
        span.set_status(Status::error("http.server_error"));
    }
    let (mut parts, body) = response.into_parts();
    let mut carrier = std::collections::HashMap::new();
    opentelemetry_sdk::propagation::TraceContextPropagator::new()
        .inject_context(&context, &mut carrier);
    if let Some(parent) = carrier
        .get("traceparent")
        .and_then(|value| value.parse().ok())
    {
        parts.headers.insert("traceparent", parent);
    }
    completion.hand_over();
    // A live event stream runs as long as its tab is open: its span ends with the answer's
    // head, so the hours after and the close that ends them are no error.
    if is_event_stream(&parts.headers) {
        span.end();
        return Response::from_parts(parts, body);
    }
    Response::from_parts(parts, crate::body::TracedBody::wrap(body, context))
}

/// The caller's trace, when the peer is the front on loopback; a fresh root otherwise.
fn trusted_parent(request: &Request) -> Context {
    let is_front = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .is_some_and(|ConnectInfo(peer)| peer.ip().is_loopback());
    if is_front {
        crate::context::parent(request.headers())
    } else {
        Context::new()
    }
}

fn is_event_stream(headers: &http::HeaderMap) -> bool {
    headers
        .get(http::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.starts_with("text/event-stream"))
}

// Cancellation can drop the handler before the response-body owner exists.
struct RequestCompletion {
    context: Context,
    is_handed_over: bool,
}

impl RequestCompletion {
    fn new(context: Context) -> Self {
        Self {
            context,
            is_handed_over: false,
        }
    }

    /// The response body ends the span from here on.
    fn hand_over(mut self) {
        self.is_handed_over = true;
    }
}

impl Drop for RequestCompletion {
    fn drop(&mut self) {
        if !self.is_handed_over {
            let span = self.context.span();
            span.set_attribute(KeyValue::new("error.type", "http.cancelled"));
            span.set_status(Status::error("http.cancelled"));
            span.end();
        }
    }
}
