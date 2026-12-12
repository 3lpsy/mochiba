use std::future::Future;

use gatehouse_trace_context::SCOPE;
use opentelemetry::context::FutureExt;
use opentelemetry::trace::{SpanKind, Status, TraceContextExt, Tracer};
use opentelemetry::{Context, KeyValue, global};

use crate::http::REQUEST_SPAN;

/// One server span around a unary gRPC call, in the shape `trace_request` gives a route: the
/// method's path as its template, continued from the caller's `traceparent` metadata. The
/// call's `grpc-status`, when it is not `0`, marks the span failed. Long-lived streams take
/// none: their units span themselves. `is_enabled` is the process's tracing switch, passed in
/// as `trace_request` takes it.
pub async fn trace_rpc<F, B>(
    is_enabled: bool,
    route: &'static str,
    headers: &http::HeaderMap,
    future: F,
) -> http::Response<B>
where
    F: Future<Output = http::Response<B>>,
{
    if !is_enabled {
        return future.await;
    }
    let tracer = global::tracer(SCOPE);
    let span = tracer
        .span_builder(REQUEST_SPAN)
        .with_kind(SpanKind::Server)
        .with_attributes([
            KeyValue::new("http.request.method", "POST"),
            KeyValue::new("http.route", route),
        ])
        .start_with_context(&tracer, &crate::context::parent(headers));
    let context = Context::new().with_span(span);
    let completion = Completion(Some(context.clone()));
    let response = future.with_context(context.clone()).await;
    let span = context.span();
    span.set_attribute(KeyValue::new(
        "http.response.status_code",
        i64::from(response.status().as_u16()),
    ));
    let is_refused = response
        .headers()
        .get("grpc-status")
        .is_some_and(|status| status.as_bytes() != b"0");
    if response.status().is_server_error() || is_refused {
        span.set_attribute(KeyValue::new("error.type", "operation.failed"));
        span.set_status(Status::error("operation.failed"));
    }
    completion.end();
    response
}

// A call dropped before it answered is cancelled, as a request is.
struct Completion(Option<Context>);

impl Completion {
    fn end(mut self) {
        if let Some(context) = self.0.take() {
            context.span().end();
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if let Some(context) = self.0.take() {
            let span = context.span();
            span.set_attribute(KeyValue::new("error.type", "http.cancelled"));
            span.set_status(Status::error("http.cancelled"));
            span.end();
        }
    }
}
