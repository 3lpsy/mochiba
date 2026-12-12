use axum::{
    Router, body::Body, extract::Request, middleware, response::IntoResponse, routing::get,
};
use opentelemetry_sdk::{
    error::OTelSdkResult,
    trace::{SdkTracerProvider, SpanData, SpanExporter},
};
use std::{
    future::pending,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    task::Poll,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    sync::{Notify, watch},
};

#[derive(Debug, Default)]
struct State {
    active: AtomicUsize,
    entered: Notify,
    spans: Mutex<Vec<SpanData>>,
}
struct Scope(Arc<State>);
impl Scope {
    fn new(state: Arc<State>) -> Self {
        state.active.fetch_add(1, Ordering::AcqRel);
        Self(state)
    }
}
impl Drop for Scope {
    fn drop(&mut self) {
        self.0.active.fetch_sub(1, Ordering::AcqRel);
    }
}
#[derive(Debug)]
struct Capture(Arc<State>);
impl SpanExporter for Capture {
    fn export(
        &self,
        spans: Vec<SpanData>,
    ) -> impl std::future::Future<Output = OTelSdkResult> + Send {
        self.0.spans.lock().unwrap().extend(spans);
        std::future::ready(Ok(()))
    }
    fn shutdown_with_timeout(&self, _: Duration) -> OTelSdkResult {
        assert_eq!(self.0.active.load(Ordering::Acquire), 0);
        Ok(())
    }
}

#[tokio::test]
async fn real_http1_http2_pending_handler_body_and_upgrade_end_before_exporter() {
    for (http2, body, upgrade) in [
        (false, false, false),
        (false, true, false),
        (true, false, false),
        (true, true, false),
        (false, false, true),
    ] {
        let state = Arc::new(State::default());
        let provider = SdkTracerProvider::builder()
            .with_simple_exporter(Capture(state.clone()))
            .build();
        opentelemetry::global::set_tracer_provider(provider.clone());
        let lifecycle = super::HttpLifecycle::default();
        let router = pending_router(&state, &lifecycle, body, upgrade);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (stop, shutdown) = watch::channel(false);
        let running = tokio::spawn(super::serve::run(
            listener,
            router,
            lifecycle.clone(),
            shutdown,
            Duration::from_millis(20),
            Duration::from_secs(1),
        ));
        let client = tokio::spawn(async move {
            if upgrade {
                let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
                socket.write_all(b"GET /api/v1/pending HTTP/1.1\r\nHost: localhost\r\nConnection: upgrade\r\nUpgrade: example\r\n\r\n").await.unwrap();
                let mut headers = [0; 1024];
                let n = socket.read(&mut headers).await.unwrap();
                assert!(
                    std::str::from_utf8(&headers[..n])
                        .unwrap()
                        .starts_with("HTTP/1.1 101")
                );
                pending::<()>().await;
            } else {
                let mut builder = reqwest::Client::builder().no_proxy();
                if http2 {
                    builder = builder.http2_prior_knowledge();
                }
                let response = builder
                    .build()
                    .unwrap()
                    .get(format!("http://{address}/api/v1/pending"))
                    .send()
                    .await;
                if let Ok(response) = response {
                    let _ = response.bytes().await;
                }
            }
        });
        tokio::time::timeout(Duration::from_secs(2), state.entered.notified())
            .await
            .unwrap();
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(2), running)
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        assert_eq!(lifecycle.pending(), 0);
        assert_eq!(state.active.load(Ordering::Acquire), 0);
        {
            let spans = state.spans.lock().unwrap();
            let expected = if upgrade {
                "operation.cancelled"
            } else {
                "http.cancelled"
            };
            assert!(
                spans.iter().any(|span| span
                    .attributes
                    .iter()
                    .any(|a| a.key.as_str() == "error.type" && a.value.to_string() == expected)),
                "missing {expected}"
            );
        }
        provider.shutdown().unwrap();
        client.abort();
        let _ = client.await;
    }
}

fn pending_router(
    state: &Arc<State>,
    lifecycle: &super::HttpLifecycle,
    body: bool,
    upgrade: bool,
) -> Router {
    let handler_state = state.clone();
    let upgrade_lifecycle = lifecycle.clone();
    Router::new()
        .route(
            "/api/v1/pending",
            get(move |mut request: Request| {
                let state = handler_state.clone();
                let lifecycle = upgrade_lifecycle.clone();
                async move {
                    if upgrade {
                        let upgraded = hyper::upgrade::on(&mut request);
                        lifecycle
                            .spawn(async move {
                                let _socket = upgraded.await.unwrap();
                                let _scope = Scope::new(state.clone());
                                state.entered.notify_one();
                                let _ = gatehouse_telemetry::operation_result(
                                    gatehouse_telemetry::Operation::SessionCommand,
                                    pending::<Result<(), &str>>(),
                                )
                                .await;
                            })
                            .unwrap();
                        return (
                            axum::http::StatusCode::SWITCHING_PROTOCOLS,
                            [("connection", "upgrade"), ("upgrade", "example")],
                        )
                            .into_response();
                    }
                    let scope = Scope::new(state.clone());
                    if body {
                        Body::from_stream(futures_util::stream::poll_fn(move |_| {
                            let _ = &scope;
                            state.entered.notify_one();
                            Poll::<Option<Result<bytes::Bytes, std::io::Error>>>::Pending
                        }))
                        .into_response()
                    } else {
                        let _scope = scope;
                        state.entered.notify_one();
                        pending::<axum::response::Response>().await
                    }
                }
            }),
        )
        .layer(middleware::from_fn_with_state(
            true,
            gatehouse_telemetry::trace_request,
        ))
}
