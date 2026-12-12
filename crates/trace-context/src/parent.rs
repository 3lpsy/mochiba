use std::future::Future;

use http::HeaderMap;
use opentelemetry::Context;
use opentelemetry::context::{FutureExt, WithContext};
use opentelemetry::trace::{SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState};

/// The context a request continues: its one valid `traceparent`, or a fresh root.
pub fn parent(headers: &HeaderMap) -> Context {
    let mut values = headers.get_all("traceparent").iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Context::new();
    };
    let Ok(value) = value.to_str() else {
        return Context::new();
    };
    let Some(parent) = parse_parent(value) else {
        return Context::new();
    };
    Context::new().with_remote_span_context(parent)
}

/// A version 00 `traceparent`, lowercase hex only. Only the sampled flag is kept, and no
/// `tracestate` or baggage is read.
pub fn parse_parent(value: &str) -> Option<SpanContext> {
    let bytes = value.as_bytes();
    if bytes.len() != 55 || !value.starts_with("00-") || bytes[35] != b'-' || bytes[52] != b'-' {
        return None;
    }
    if !bytes.iter().enumerate().all(|(index, byte)| {
        matches!(index, 2 | 35 | 52) || byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
    }) {
        return None;
    }
    let trace = TraceId::from_hex(&value[3..35]).ok()?;
    let span = SpanId::from_hex(&value[36..52]).ok()?;
    if trace == TraceId::INVALID || span == SpanId::INVALID {
        return None;
    }
    let flags = u8::from_str_radix(&value[53..55], 16).ok()? & 1;
    Some(SpanContext::new(
        trace,
        span,
        TraceFlags::new(flags),
        true,
        TraceState::default(),
    ))
}

/// Runs work that another process asked for under the `traceparent` it sent, or as a fresh
/// root when it sent none or a malformed one. The orchestrator continues the server's trace so.
pub fn in_remote_context<F: Future>(traceparent: Option<&str>, future: F) -> WithContext<F> {
    let context = traceparent
        .and_then(parse_parent)
        .map_or_else(Context::new, |parent| {
            Context::new().with_remote_span_context(parent)
        });
    future.with_context(context)
}
