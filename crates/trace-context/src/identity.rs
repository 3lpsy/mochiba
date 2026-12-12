use opentelemetry::Context;
use opentelemetry::trace::TraceContextExt;

/// The ids a log line carries so it can be found from its trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceIdentity {
    pub trace_id: String,
    pub span_id: String,
    pub trace_flags: u8,
}

/// The trace the current task is part of, or `None` outside any span or with tracing off.
pub fn current_identity() -> Option<TraceIdentity> {
    let context = Context::current();
    let span = context.span();
    let value = span.span_context();
    value.is_valid().then(|| TraceIdentity {
        trace_id: value.trace_id().to_string(),
        span_id: value.span_id().to_string(),
        trace_flags: value.trace_flags().to_u8(),
    })
}
