#[path = "tests/headers.rs"]
mod private_headers;
#[path = "tests/settings.rs"]
mod settings;
#[path = "tests/transport.rs"]
mod transport;

use std::sync::{Arc, Mutex};

use crate::settings::TracingSettings;
use opentelemetry::{
    Context, KeyValue,
    trace::{
        Span, SpanContext, SpanId, TraceContextExt, TraceFlags, TraceId, TraceState, Tracer,
        TracerProvider,
    },
};
use opentelemetry_sdk::{
    Resource,
    error::OTelSdkResult,
    trace::{Sampler, SdkTracerProvider, SpanData, SpanExporter},
};

use crate::{
    TracingRuntime, context, headers,
    processor::{Processor, State},
};

#[derive(Clone, Debug)]
struct Capture(Arc<Mutex<Vec<SpanData>>>);

impl SpanExporter for Capture {
    fn export(
        &self,
        spans: Vec<SpanData>,
    ) -> impl std::future::Future<Output = OTelSdkResult> + Send {
        self.0.lock().unwrap().extend(spans);
        std::future::ready(Ok(()))
    }
}

#[test]
fn disabled_runtime_does_not_read_export_credentials_or_create_a_worker() {
    let settings = TracingSettings {
        endpoint: "not a URL".into(),
        headers_file: Some("/does/not/exist".into()),
        ca_file: Some("/does/not/exist".into()),
        sample_rate: f64::NAN,
        ..Default::default()
    };
    let runtime = TracingRuntime::new(&settings, "9.8.7", None).unwrap();
    assert!(!runtime.is_enabled());
    assert_eq!(runtime.statistics().queued, 0);
}

#[test]
fn traceparent_requires_the_exact_supported_format_and_nonzero_ids() {
    let valid = "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01";
    let parent = context::parse_parent(valid).unwrap();
    assert_eq!(
        parent.trace_id().to_string(),
        "0123456789abcdef0123456789abcdef"
    );
    assert!(parent.is_remote());
    for value in [
        "",
        "00-00000000000000000000000000000000-0123456789abcdef-01",
        "00-0123456789abcdef0123456789abcdef-0000000000000000-01",
        "01-0123456789abcdef0123456789abcdef-0123456789abcdef-01",
        "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01,secret",
        "00-0123456789abcdef0123456789abcdeF-0123456789abcdef-01",
    ] {
        assert!(context::parse_parent(value).is_none(), "{value}");
    }
}

#[test]
fn duplicate_parent_headers_and_all_baggage_are_ignored() {
    let value = "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01";
    let mut headers = http::HeaderMap::new();
    headers.append("traceparent", value.parse().unwrap());
    headers.insert("baggage", "email=private@example.invalid".parse().unwrap());
    let context = context::parent(&headers);
    assert!(context.span().span_context().is_valid());
    headers.append("traceparent", value.parse().unwrap());
    assert!(!context::parent(&headers).span().span_context().is_valid());
}

#[test]
fn private_headers_reject_duplicates_controls_transport_fields_and_non_strings() {
    for bytes in [
        br#"{"Authorization":"first","authorization":"second"}"#.as_slice(),
        br#"{"Authorization":"first","Authorization":"second"}"#,
        br#"{"Host":"redirect.example"}"#,
        br#"{"Authorization":"secret\r\nOther: value"}"#,
        br#"{"Authorization":123}"#,
    ] {
        assert!(headers::parse(bytes).is_err());
    }
    let parsed =
        headers::parse(br#"{"Authorization":"Bearer secret","stream-name":"traces"}"#).unwrap();
    assert_eq!(parsed["authorization"], "Bearer secret");
    assert!(parsed["authorization"].is_sensitive());
    assert!(!format!("{parsed:?}").contains("secret"));
}

#[test]
fn explicit_processor_filters_foreign_spans_and_private_attributes() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(State::default());
    let processor = Processor::new(
        Capture(captured.clone()),
        &Resource::builder_empty().build(),
        state.clone(),
    )
    .unwrap();
    let provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::AlwaysOn)
        .with_span_processor(processor)
        .build();
    let tracer = provider.tracer("gatehouse.explicit");
    let mut span = tracer.start("http.request.handle");
    span.set_attribute(KeyValue::new("http.route", "/api/v1/sessions/{id}"));
    span.set_attribute(KeyValue::new(
        "http.request.header.authorization",
        "Bearer secret",
    ));
    span.add_event(
        "private event",
        vec![KeyValue::new("email", "private@example.invalid")],
    );
    span.end();
    // An outbound unit may say its kind and counts, never where it went or what it carried.
    let mut call = tracer.start("agent.request");
    call.set_attribute(KeyValue::new("gatehouse.destination", "agent"));
    call.set_attribute(KeyValue::new("gatehouse.session_id", "session-1"));
    call.set_attribute(KeyValue::new("gatehouse.action", "respond_approval"));
    call.set_attribute(KeyValue::new("http.request.resend_count", 1_i64));
    call.set_attribute(KeyValue::new(
        "gatehouse.session_id",
        "fix the failing test",
    ));
    call.set_attribute(KeyValue::new(
        "gatehouse.destination",
        "agent.internal:4096",
    ));
    call.set_attribute(KeyValue::new(
        "url.full",
        "https://llm.example.com/v1?key=secret",
    ));
    call.set_attribute(KeyValue::new("gen_ai.prompt", "the user's prompt"));
    call.end();
    provider
        .tracer("foreign.library")
        .start("http.request.handle")
        .end();
    tracer.start("raw https://feed.example/?secret=value").end();
    provider.force_flush().unwrap();
    provider.shutdown().unwrap();
    let captured = captured.lock().unwrap();
    assert_eq!(captured.len(), 2);
    assert_eq!(
        captured[0].attributes,
        vec![KeyValue::new("http.route", "/api/v1/sessions/{id}")]
    );
    assert_eq!(
        captured[1].attributes,
        vec![
            KeyValue::new("gatehouse.destination", "agent"),
            KeyValue::new("gatehouse.session_id", "session-1"),
            KeyValue::new("gatehouse.action", "respond_approval"),
            KeyValue::new("http.request.resend_count", 1_i64),
        ]
    );
    assert_eq!(captured[0].events.events, Vec::new());
    assert_eq!(state.statistics.snapshot().exported, 2);
}

#[test]
fn remote_sampled_flag_cannot_override_local_zero_sampling() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let state = Arc::new(State::default());
    let processor = Processor::new(
        Capture(captured.clone()),
        &Resource::builder_empty().build(),
        state,
    )
    .unwrap();
    let provider = SdkTracerProvider::builder()
        .with_sampler(Sampler::TraceIdRatioBased(0.0))
        .with_span_processor(processor)
        .build();
    let parent = SpanContext::new(
        TraceId::from(42),
        SpanId::from(7),
        TraceFlags::SAMPLED,
        true,
        TraceState::default(),
    );
    let context = Context::new().with_remote_span_context(parent);
    provider
        .tracer("gatehouse.explicit")
        .start_with_context("http.request.handle", &context)
        .end();
    provider.force_flush().unwrap();
    provider.shutdown().unwrap();
    assert!(captured.lock().unwrap().is_empty());
}

#[tokio::test]
async fn explicit_context_tracks_async_polls_without_leaking_afterwards() {
    use opentelemetry::context::FutureExt;
    let provider = SdkTracerProvider::builder().build();
    let span = provider.tracer("gatehouse.explicit").start("session.start");
    let context = Context::new().with_span(span);
    let expected = context.span().span_context().trace_id().to_string();
    let identity = async {
        tokio::task::yield_now().await;
        crate::current_identity().unwrap()
    }
    .with_context(context)
    .await;
    assert_eq!(identity.trace_id, expected);
    assert!(crate::current_identity().is_none());
    provider.shutdown().unwrap();
}
