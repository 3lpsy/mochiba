use std::fmt;
use tracing::{Event, Subscriber};
use tracing_subscriber::{
    fmt::{FmtContext, FormatEvent, FormatFields, format::Writer},
    registry::LookupSpan,
};

pub(crate) struct CorrelatedJson;

impl<S, N> FormatEvent<S, N> for CorrelatedJson
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        context: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let mut rendered = String::new();
        tracing_subscriber::fmt::format()
            .json()
            .flatten_event(true)
            .with_current_span(true)
            .with_span_list(false)
            .format_event(context, Writer::new(&mut rendered), event)?;
        let mut value: serde_json::Value =
            serde_json::from_str(&rendered).map_err(|_| fmt::Error)?;
        let fields = value.as_object_mut().ok_or(fmt::Error)?;
        // Caller fields cannot impersonate the active validated trace context.
        for key in ["trace_id", "span_id", "trace_flags"] {
            fields.remove(key);
        }
        if let Some(identity) = gatehouse_trace_context::current_identity() {
            fields.insert("trace_id".into(), identity.trace_id.into());
            fields.insert("span_id".into(), identity.span_id.into());
            fields.insert("trace_flags".into(), identity.trace_flags.into());
        }
        writeln!(
            writer,
            "{}",
            serde_json::to_string(&value).map_err(|_| fmt::Error)?
        )
    }
}
