// Standalone integration binary because this test installs the process-wide global tracer provider.
use axum::{
    Router,
    body::{Body, to_bytes},
    extract::ConnectInfo,
    middleware,
    routing::get,
};
use http::Request;
use opentelemetry_sdk::{
    error::OTelSdkResult,
    trace::{SdkTracerProvider, SpanData, SpanExporter},
};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
};
use tower::ServiceExt;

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

#[tokio::test]
async fn matched_request_links_safe_span_and_log_context_without_exporting_request_data() {
    let captured = Arc::new(Mutex::new(Vec::new()));
    let provider = SdkTracerProvider::builder()
        .with_simple_exporter(Capture(captured.clone()))
        .build();
    opentelemetry::global::set_tracer_provider(provider.clone());
    let router = Router::new()
        .route(
            "/api/v1/sessions/{id}",
            get(|| async {
                let identity = mochiba_telemetry::current_identity().unwrap();
                assert_eq!(identity.trace_id, "0123456789abcdef0123456789abcdef");
                "ok"
            }),
        )
        .route("/health", get(|| async { "ok" }))
        .layer(middleware::from_fn_with_state(
            true,
            mochiba_telemetry::trace_request,
        ));
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/sessions/private-id?token=secret")
                .header("authorization", "Bearer secret")
                .header("baggage", "user=private")
                .header(
                    "traceparent",
                    "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01",
                )
                .extension(ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 40_000))))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let header = response.headers()["traceparent"]
        .to_str()
        .unwrap()
        .to_owned();
    assert!(header.starts_with("00-0123456789abcdef0123456789abcdef-"));
    to_bytes(response.into_body(), 128).await.unwrap();
    let probe = router
        .oneshot(
            Request::builder()
                .uri("/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(!probe.headers().contains_key("traceparent"));
    to_bytes(probe.into_body(), 128).await.unwrap();
    assert_disabled_tracing().await;
    let cancelled = Router::new()
        .route(
            "/api/v1/pending",
            get(|| async {
                std::future::pending::<()>().await;
                "unreachable"
            }),
        )
        .layer(middleware::from_fn_with_state(
            true,
            mochiba_telemetry::trace_request,
        ));
    assert!(
        tokio::time::timeout(
            std::time::Duration::from_millis(10),
            cancelled.oneshot(
                Request::builder()
                    .uri("/api/v1/pending")
                    .body(Body::empty())
                    .unwrap()
            )
        )
        .await
        .is_err()
    );
    assert_stream_span_ends_with_its_head(&captured).await;
    assert_untrusted_peers_start_their_own_trace().await;
    provider.shutdown().unwrap();
    let spans = captured.lock().unwrap();
    assert_eq!(spans.len(), 5);
    assert_roots(&spans[3..]);
    assert!(
        spans[1]
            .attributes
            .iter()
            .any(|a| a.key.as_str() == "error.type" && a.value.to_string() == "http.cancelled")
    );
    assert_eq!(spans[0].parent_span_id.to_string(), "0123456789abcdef");
    let attributes = format!("{:?}", spans[0].attributes);
    assert!(attributes.contains("/api/v1/sessions/{id}"));
    assert!(!attributes.contains("private") && !attributes.contains("secret"));
    assert!(mochiba_telemetry::current_identity().is_none());
}

async fn assert_disabled_tracing() {
    let disabled = Router::new()
        .route(
            "/api/v1/off",
            get(|| async {
                assert!(mochiba_telemetry::current_identity().is_none());
                "off"
            }),
        )
        .layer(middleware::from_fn_with_state(
            false,
            mochiba_telemetry::trace_request,
        ));
    let off = disabled
        .oneshot(
            Request::builder()
                .uri("/api/v1/off")
                .header(
                    "traceparent",
                    "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01",
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert!(!off.headers().contains_key("traceparent"));
    to_bytes(off.into_body(), 128).await.unwrap();
}

/// An event stream's span is exported once its head is sent, while the body is still open.
async fn assert_stream_span_ends_with_its_head(captured: &Arc<Mutex<Vec<SpanData>>>) {
    let stream = Router::new()
        .route(
            "/api/v1/events",
            get(|| async {
                let body = Body::from_stream(futures_util::stream::pending::<
                    Result<Vec<u8>, std::io::Error>,
                >());
                ([(http::header::CONTENT_TYPE, "text/event-stream")], body)
            }),
        )
        .layer(middleware::from_fn_with_state(
            true,
            mochiba_telemetry::trace_request,
        ));
    let before = captured.lock().unwrap().len();
    let open = stream
        .oneshot(
            Request::builder()
                .uri("/api/v1/events")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(captured.lock().unwrap().len(), before + 1);
    drop(open);
}

/// A `traceparent` from a peer other than the loopback front, or from no known peer, is ignored.
async fn assert_untrusted_peers_start_their_own_trace() {
    let router = Router::new()
        .route(
            "/api/v1/roots",
            get(|| async {
                let identity = mochiba_telemetry::current_identity().unwrap();
                assert_ne!(identity.trace_id, "0123456789abcdef0123456789abcdef");
                "root"
            }),
        )
        .layer(middleware::from_fn_with_state(
            true,
            mochiba_telemetry::trace_request,
        ));
    for peer in [Some([203, 0, 113, 7]), None] {
        let mut request = Request::builder()
            .uri("/api/v1/roots")
            .header(
                "traceparent",
                "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01",
            )
            .body(Body::empty())
            .unwrap();
        if let Some(peer) = peer {
            request
                .extensions_mut()
                .insert(ConnectInfo(SocketAddr::from((peer, 40_000))));
        }
        let response = router.clone().oneshot(request).await.unwrap();
        to_bytes(response.into_body(), 128).await.unwrap();
    }
}

fn assert_roots(spans: &[SpanData]) {
    for root in spans {
        assert_ne!(root.parent_span_id.to_string(), "0123456789abcdef");
        assert_ne!(
            root.span_context.trace_id().to_string(),
            "0123456789abcdef0123456789abcdef"
        );
    }
}
