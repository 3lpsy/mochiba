//! Optional export of traces over OTLP/HTTP. Off unless `<PREFIX>_TRACING_ENABLED` turns it on:
//! then the spans `mochiba-trace-context` names leave through one bounded queue, and nothing else.

mod body;
mod context;
mod dns;
mod executor;
mod headers;
mod http;
mod outage;
mod policy;
mod processor;
mod rpc;
mod runtime;
mod settings;
mod transport;
mod worker;

pub use gatehouse_trace_context::{
    Operation, TraceIdentity, current_identity, in_current_context, operation, operation_result,
};
pub use http::{REQUEST_SPAN, trace_request};
pub use processor::{Statistics, StatisticsSnapshot};
pub use rpc::trace_rpc;
pub use runtime::TracingRuntime;
pub use settings::TracingSettings;

#[cfg(test)]
mod tests;
