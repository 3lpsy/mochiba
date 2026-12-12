// Standalone integration binary because this test installs the process-wide global tracer provider.
use opentelemetry::trace::Status;
use opentelemetry_sdk::{
    error::OTelSdkResult,
    trace::{SdkTracerProvider, SpanData, SpanExporter},
};
use std::sync::{Arc, Mutex};

const PARENT: &str = "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01";
const TRACE: &str = "0123456789abcdef0123456789abcdef";
const ROUTE: &str = "/gatehouse.orchestrator.v1.OrchestratorGateway/Renew";

#[derive(Debug, Clone)]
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

fn headers() -> http::HeaderMap {
    let mut headers = http::HeaderMap::new();
    headers.insert("traceparent", PARENT.parse().unwrap());
    headers.insert("authorization", "Bearer secret".parse().unwrap());
    headers
}

fn answer(grpc_status: &str) -> http::Response<()> {
    http::Response::builder()
        .header("grpc-status", grpc_status)
        .body(())
        .unwrap()
}

#[tokio::test]
async fn unary_call_continues_the_callers_trace_and_a_refusal_fails_its_span() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(Capture(captured.clone()))
        .build();
    opentelemetry::global::set_tracer_provider(provider.clone());

    let answered = mochiba_telemetry::trace_rpc(true, ROUTE, &headers(), async {
        let identity = mochiba_telemetry::current_identity().unwrap();
        assert_eq!(identity.trace_id, TRACE);
        answer("0")
    })
    .await;
    assert_eq!(answered.status(), http::StatusCode::OK);
    mochiba_telemetry::trace_rpc(true, ROUTE, &headers(), async { answer("7") }).await;
    mochiba_telemetry::trace_rpc(false, ROUTE, &headers(), async {
        assert!(mochiba_telemetry::current_identity().is_none());
        answer("0")
    })
    .await;

    provider.shutdown().unwrap();
    let spans = captured.lock().unwrap();
    assert_eq!(spans.len(), 2, "a disabled call exports nothing");
    for span in spans.iter() {
        assert_eq!(span.span_context.trace_id().to_string(), TRACE);
        assert_eq!(span.parent_span_id.to_string(), "0123456789abcdef");
        let attributes = format!("{:?}", span.attributes);
        assert!(attributes.contains(ROUTE));
        assert!(!attributes.contains("secret"));
    }
    assert_eq!(spans[0].status, Status::Unset);
    assert!(matches!(spans[1].status, Status::Error { .. }));
}
