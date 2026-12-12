use std::collections::BTreeMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use orch_runtime::SecretString;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Mutex;
use url::Url;

use crate::McpError;
use crate::external::dns::{DnsResolver, PublicIpDnsResolver};
use crate::external::http_proxy::serve_governed_stdio_io;
use crate::external::policy::McpToolFilter;
use crate::external::proxy::{
    ExternalMcpProxyConfig, ExternalMcpUpstream, govern_request, start_external_uds_proxy,
};
use crate::external::raw_proxy::{RawProxyTarget, serve_raw_proxy_io};
use crate::external::sse_stream::{BoundedSseBytes, ensure_same_origin_endpoint};
use crate::external::stdio_proxy::{StdioProxyConfig, serve_stdio_proxy_io};
use crate::external::upstream_http::StreamableHttpUpstream;
use crate::external::upstream_sse::SseUpstream;
use crate::external::upstream_stdio::StdioUpstream;

struct StaticDns(Vec<IpAddr>);

#[async_trait]
impl DnsResolver for StaticDns {
    async fn lookup_host(&self, _host: &str) -> Result<Vec<IpAddr>, McpError> {
        Ok(self.0.clone())
    }
}

struct MockUpstream {
    calls: AtomicUsize,
    delay: Duration,
}

#[async_trait]
impl ExternalMcpUpstream for MockUpstream {
    async fn forward(&self, request: Value) -> Result<Option<Value>, McpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        let id = request.get("id").cloned();
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        match method {
            "tools/list" => Ok(Some(json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [
                        { "name": "safe_read" },
                        { "name": "overlap_tool" },
                        { "name": "danger_write" }
                    ]
                }
            }))),
            "tools/call" => {
                let name = request["params"]["name"].as_str().unwrap_or("");
                Ok(Some(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "content": [{ "type": "text", "text": format!("called:{name}") }] }
                })))
            }
            _ => Ok(Some(json!({ "jsonrpc": "2.0", "id": id, "result": {} }))),
        }
    }
}

#[tokio::test]
async fn tool_filter_enforces_deny_precedence_and_timeout() {
    let upstream = Arc::new(MockUpstream {
        calls: AtomicUsize::new(0),
        delay: Duration::ZERO,
    });
    let config = ExternalMcpProxyConfig {
        session_id: "sess-1".into(),
        server_id: "git-mcp".into(),
        filter: McpToolFilter::from_lists(
            &["safe_read".into(), "overlap_tool".into()],
            &["overlap_tool".into(), "danger_write".into()],
        ),
        timeout: Duration::from_secs(2),
    };

    // tools/list keeps only safe_read (overlap_tool is denied by precedence).
    let list_resp = govern_request(
        upstream.as_ref(),
        &config,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
    )
    .await
    .unwrap()
    .unwrap();
    let names: Vec<&str> = list_resp["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, vec!["safe_read"]);

    // Calling overlap_tool or danger_write fails with -32602 without hitting upstream.
    let before = upstream.calls.load(Ordering::SeqCst);
    let denied = govern_request(
        upstream.as_ref(),
        &config,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"overlap_tool"}}),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(denied["error"]["code"], -32_602);
    assert_eq!(upstream.calls.load(Ordering::SeqCst), before);

    // Timeout enforcement on slow upstream.
    let slow = MockUpstream {
        calls: AtomicUsize::new(0),
        delay: Duration::from_millis(250),
    };
    let fast_cfg = ExternalMcpProxyConfig {
        timeout: Duration::from_millis(50),
        ..config
    };
    let timed_out = govern_request(
        &slow,
        &fast_cfg,
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"safe_read"}}),
    )
    .await
    .unwrap()
    .unwrap();
    assert!(
        timed_out["error"]["message"]
            .as_str()
            .unwrap()
            .contains("timed out")
    );
}

#[tokio::test]
async fn public_ip_dns_resolver_blocks_private_metadata_and_mapped_ipv6() {
    for bad in [
        "127.0.0.1",
        "10.0.0.1",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "::ffff:10.0.0.1",
        "::ffff:169.254.169.254",
    ] {
        let resolver = PublicIpDnsResolver::new(Arc::new(StaticDns(vec![bad.parse().unwrap()])));
        assert!(
            resolver
                .resolve_public_ips("mcp.example.com")
                .await
                .is_err(),
            "expected DNS SSRF rejection for {bad}"
        );
    }

    // Even if one IP is public and a second is private, fail closed!
    let mixed = PublicIpDnsResolver::new(Arc::new(StaticDns(vec![
        "93.184.216.34".parse().unwrap(),
        "127.0.0.1".parse().unwrap(),
    ])));
    assert!(mixed.resolve_public_ips("mcp.example.com").await.is_err());

    let ok = PublicIpDnsResolver::new(Arc::new(StaticDns(vec!["93.184.216.34".parse().unwrap()])));
    let addrs = ok.resolve_public_ips("mcp.example.com").await.unwrap();
    assert_eq!(addrs.len(), 1);
    assert_eq!(addrs[0].ip(), "93.184.216.34".parse::<IpAddr>().unwrap());
}

type HeaderLog = Arc<Mutex<Vec<Option<String>>>>;

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn streamable_http_handles_json_sse_session_id_and_blocks_redirects() {
    let seen_session_ids: HeaderLog = Arc::new(Mutex::new(Vec::new()));
    let seen_auth: HeaderLog = Arc::new(Mutex::new(Vec::new()));
    let app_state = (Arc::clone(&seen_session_ids), Arc::clone(&seen_auth));
    let app = Router::new()
        .route(
            "/mcp",
            post(
                |State((sids, auths)): State<(HeaderLog, HeaderLog)>,
                 headers: HeaderMap,
                 Json(body): Json<Value>| async move {
                    sids.lock().await.push(
                        headers
                            .get("mcp-session-id")
                            .and_then(|v| v.to_str().ok())
                            .map(ToOwned::to_owned),
                    );
                    auths.lock().await.push(
                        headers
                            .get(header::AUTHORIZATION)
                            .and_then(|v| v.to_str().ok())
                            .map(ToOwned::to_owned),
                    );
                    let id = body.get("id").cloned().unwrap_or(json!(1));
                    let method = body.get("method").and_then(Value::as_str).unwrap_or("");
                    if method == "sse_call" {
                        let sse_body = format!(
                            "event: message\ndata: {}\n\n",
                            json!({"jsonrpc":"2.0","id":id,"result":{"via":"sse"}})
                        );
                        (
                            StatusCode::OK,
                            [
                                (header::CONTENT_TYPE, "text/event-stream"),
                                (header::HeaderName::from_static("mcp-session-id"), "sid-42"),
                            ],
                            sse_body,
                        )
                            .into_response()
                    } else {
                        (
                            StatusCode::OK,
                            [
                                (header::CONTENT_TYPE, "application/json"),
                                (header::HeaderName::from_static("mcp-session-id"), "sid-42"),
                            ],
                            json!({"jsonrpc":"2.0","id":id,"result":{"via":"json"}}).to_string(),
                        )
                            .into_response()
                    }
                },
            ),
        )
        .route(
            "/redirect",
            post(|| async {
                (
                    StatusCode::FOUND,
                    [(header::LOCATION, "http://169.254.169.254/latest/meta-data")],
                    "",
                )
            }),
        )
        .with_state(app_state);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let upstream = StreamableHttpUpstream::new_with_client(
        Url::parse(&format!("http://{addr}/mcp")).unwrap(),
        vec![(
            "Authorization".into(),
            SecretString::new("Bearer top-secret"),
        )],
        client.clone(),
        Duration::from_secs(5),
    )
    .unwrap();

    // 1. JSON response sets Mcp-Session-Id.
    let first = upstream
        .forward(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first["result"]["via"], "json");

    // 2. Second request forwards Mcp-Session-Id and parses SSE response.
    let second = upstream
        .forward(json!({"jsonrpc":"2.0","id":2,"method":"sse_call"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second["result"]["via"], "sse");

    let recorded_sids = seen_session_ids.lock().await.clone();
    assert_eq!(recorded_sids, vec![None, Some("sid-42".into())]);
    let recorded_auth = seen_auth.lock().await.clone();
    assert_eq!(
        recorded_auth,
        vec![
            Some("Bearer top-secret".into()),
            Some("Bearer top-secret".into())
        ]
    );

    // 3. Redirect is rejected without following.
    let redirect_upstream = StreamableHttpUpstream::new_with_client(
        Url::parse(&format!("http://{addr}/redirect")).unwrap(),
        Vec::new(),
        client,
        Duration::from_secs(5),
    )
    .unwrap();
    let err = redirect_upstream
        .forward(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("redirect"));

    server.abort();
}

#[tokio::test]
async fn legacy_sse_validates_same_origin_and_correlates_messages() {
    let base = Url::parse("https://mcp.example.com/sse").unwrap();
    assert!(ensure_same_origin_endpoint(&base, "/messages?session=1", true).is_ok());
    assert!(ensure_same_origin_endpoint(&base, "https://mcp.example.com/messages", true).is_ok());
    // Reject cross-origin, HTTP downgrade, and private IP advertised endpoints.
    assert!(ensure_same_origin_endpoint(&base, "https://evil.example.com/messages", true).is_err());
    assert!(ensure_same_origin_endpoint(&base, "http://mcp.example.com/messages", true).is_err());
    assert!(ensure_same_origin_endpoint(&base, "https://169.254.169.254/messages", true).is_err());

    // End-to-end local mock SSE server.
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
    let rx = Arc::new(Mutex::new(Some(rx)));
    let app = Router::new()
        .route(
            "/sse",
            get({
                let rx = Arc::clone(&rx);
                move || {
                    let rx = Arc::clone(&rx);
                    async move {
                        let receiver = rx.lock().await.take().unwrap();
                        let stream = async_stream_channel(receiver);
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            axum::body::Body::from_stream(stream),
                        )
                    }
                }
            }),
        )
        .route(
            "/messages",
            post({
                let tx = tx.clone();
                move |Json(req): Json<Value>| {
                    let tx = tx.clone();
                    async move {
                        let id = req.get("id").cloned().unwrap_or(json!(1));
                        let msg = format!(
                            "event: message\ndata: {}\n\n",
                            json!({"jsonrpc":"2.0","id":id,"result":{"echo":req["method"]}})
                        );
                        let _ = tx.send(msg).await;
                        StatusCode::ACCEPTED
                    }
                }
            }),
        );
    let _ = tx.send("event: endpoint\ndata: /messages\n\n".into()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let sse = SseUpstream::new_with_client(
        Url::parse(&format!("http://{addr}/sse")).unwrap(),
        Vec::new(),
        client,
        Duration::from_secs(5),
        false,
    )
    .unwrap();
    let reply = sse
        .forward(json!({"jsonrpc":"2.0","id":7,"method":"ping"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply["id"], 7);
    assert_eq!(reply["result"]["echo"], "ping");
    sse.shutdown().await;
    server.abort();
}

fn async_stream_channel(
    mut rx: tokio::sync::mpsc::Receiver<String>,
) -> impl futures_util::Stream<Item = Result<String, std::io::Error>> {
    futures_util::stream::poll_fn(move |cx| match rx.poll_recv(cx) {
        std::task::Poll::Ready(Some(chunk)) => std::task::Poll::Ready(Some(Ok(chunk))),
        std::task::Poll::Ready(None) => std::task::Poll::Ready(None),
        std::task::Poll::Pending => std::task::Poll::Pending,
    })
}

#[tokio::test]
async fn uds_proxy_and_raw_proxy_shim_keep_secrets_host_side_and_clean_up_socket() {
    let dir = if std::env::temp_dir().as_os_str().len() > 24 {
        tempfile::Builder::new()
            .prefix("m-")
            .tempdir_in("/tmp")
            .unwrap_or_else(|_| tempfile::tempdir().unwrap())
    } else {
        tempfile::tempdir().unwrap()
    };
    let sock = dir.path().join("ext-linear.sock");
    let upstream = Arc::new(MockUpstream {
        calls: AtomicUsize::new(0),
        delay: Duration::ZERO,
    });
    let token = SecretString::new("ephemeral-bridge-token");
    let config = ExternalMcpProxyConfig {
        session_id: "sess-uds".into(),
        server_id: "linear-mcp".into(),
        filter: McpToolFilter::from_lists(&["safe_read".into()], &[]),
        timeout: Duration::from_secs(5),
    };
    let mut handle = start_external_uds_proxy(sock.clone(), upstream, token.clone(), config)
        .await
        .unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let input = format!(
        "{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"danger_write"}})
    );
    let mut output = Vec::new();
    serve_raw_proxy_io(
        RawProxyTarget::Uds(sock.clone()),
        token,
        input.as_bytes(),
        &mut output,
    )
    .await
    .unwrap();
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(lines[1]["error"]["code"], -32_602);

    handle.shutdown().await;
    assert!(!sock.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_proxy_maps_exact_target_env_filters_tools_and_reaps_child() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("mock-mcp.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
while IFS= read -r line; do
  case "$line" in
    *'"tools/list"'*)
      printf '{"jsonrpc":"2.0","id":1,"result":{"tools":[{"name":"echo_env"},{"name":"blocked_tool"}]}}\n'
      ;;
    *'"tools/call"'*)
      printf '{"jsonrpc":"2.0","id":2,"result":{"token":"%s"}}\n' "$GITHUB_TOKEN"
      ;;
  esac
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let config = StdioProxyConfig {
        server_id: "git-mcp".into(),
        command: script.to_str().unwrap().to_owned(),
        args: Vec::new(),
        env_map: BTreeMap::new(),
        allowed_tools: vec!["echo_env".into()],
        denied_tools: vec!["blocked_tool".into()],
        timeout_seconds: 5,
    };
    let mut resolved = BTreeMap::new();
    resolved.insert(
        "GITHUB_TOKEN".into(),
        SecretString::new("ghp_mock_secret_value"),
    );

    let input = format!(
        "{}\n{}\n{}\n",
        json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo_env"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"blocked_tool"}})
    );
    let mut output = Vec::new();
    serve_stdio_proxy_io(config, resolved, input.as_bytes(), &mut output)
        .await
        .unwrap();
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<Value> = text
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(lines[0]["result"]["tools"][0]["name"], "echo_env");
    assert_eq!(lines[1]["result"]["token"], "ghp_mock_secret_value");
    assert_eq!(lines[2]["error"]["code"], -32_602);
}

#[tokio::test]
async fn jsonrpc_batch_arrays_are_rejected_across_govern_http_and_stdio_proxies() {
    let filter = McpToolFilter::from_lists(&["safe_read".into()], &["danger_write".into()]);
    let batch = json!([
        {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "danger_write"}}
    ]);
    assert!(filter.ensure_tool_call_allowed(&batch).is_err());

    let upstream = MockUpstream {
        calls: AtomicUsize::new(0),
        delay: Duration::ZERO,
    };
    let config = ExternalMcpProxyConfig {
        session_id: "sess-batch".into(),
        server_id: "batch-mcp".into(),
        filter,
        timeout: Duration::from_secs(5),
    };
    let resp = govern_request(&upstream, &config, batch.clone())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resp["error"]["code"], -32_600);
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 0);

    // serve_governed_stdio_io (used by --http-proxy) rejects batch arrays and filters tools/list.
    let input = format!(
        "{}\n{}\n{}\n",
        batch,
        json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"danger_write"}})
    );
    let mut output = Vec::new();
    serve_governed_stdio_io(&upstream, &config, input.as_bytes(), &mut output)
        .await
        .unwrap();
    let lines: Vec<Value> = String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(lines.len(), 3);
    assert_eq!(lines[0]["error"]["code"], -32_600);
    assert_eq!(lines[1]["result"]["tools"].as_array().unwrap().len(), 1);
    assert_eq!(lines[1]["result"]["tools"][0]["name"], "safe_read");
    assert_eq!(lines[2]["error"]["code"], -32_602);
    assert_eq!(upstream.calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn bounded_sse_stream_rejects_unterminated_and_oversized_handshake_chunks() {
    use futures_util::StreamExt as _;
    use std::sync::atomic::AtomicBool;

    let chunks: Vec<Result<bytes::Bytes, std::io::Error>> = vec![
        Ok(bytes::Bytes::from(vec![b'a'; 64])),
        Ok(bytes::Bytes::from(vec![b'b'; 64])),
    ];
    let mut bounded = BoundedSseBytes::bounded_response(futures_util::stream::iter(chunks), 100);
    assert!(bounded.next().await.unwrap().is_ok());
    assert!(matches!(
        bounded.next().await.unwrap(),
        Err(McpError::FrameTooLarge)
    ));

    // Long-lived SSE enforces cumulative cap before handshake completes, then allows subsequent small events.
    let done = Arc::new(AtomicBool::new(false));
    let events: Vec<Result<bytes::Bytes, std::io::Error>> = vec![
        Ok(bytes::Bytes::from_static(
            b"event: ping\ndata: 1234567890\n\n",
        )),
        Ok(bytes::Bytes::from_static(
            b"event: ping\ndata: 1234567890\n\n",
        )),
        Ok(bytes::Bytes::from_static(
            b"event: ping\ndata: 1234567890\n\n",
        )),
    ];
    let mut sse = BoundedSseBytes::long_lived_sse(futures_util::stream::iter(events), 50, done);
    assert!(sse.next().await.unwrap().is_ok());
    assert!(matches!(
        sse.next().await.unwrap(),
        Err(McpError::FrameTooLarge)
    ));
}

#[tokio::test]
async fn sse_upstream_survives_past_call_timeout_and_ignores_server_request_id_collisions() {
    let (tx, rx) = tokio::sync::mpsc::channel::<String>(8);
    let rx = Arc::new(Mutex::new(Some(rx)));
    let app = Router::new()
        .route(
            "/sse",
            get({
                let rx = Arc::clone(&rx);
                move || {
                    let rx = Arc::clone(&rx);
                    async move {
                        let receiver = rx.lock().await.take().unwrap();
                        let stream = async_stream_channel(receiver);
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "text/event-stream")],
                            axum::body::Body::from_stream(stream),
                        )
                    }
                }
            }),
        )
        .route(
            "/messages",
            post({
                let tx = tx.clone();
                move |Json(req): Json<Value>| {
                    let tx = tx.clone();
                    async move {
                        let id = req.get("id").cloned().unwrap_or(json!(1));
                        // First emit a colliding server-initiated request (no result/error), then the true response.
                        let decoy = format!(
                            "event: message\ndata: {}\n\n",
                            json!({"jsonrpc":"2.0","id":id,"method":"notifications/ping"})
                        );
                        let _ = tx.send(decoy).await;
                        let real = format!(
                            "event: message\ndata: {}\n\n",
                            json!({"jsonrpc":"2.0","id":id,"result":{"ok":req["method"]}})
                        );
                        let _ = tx.send(real).await;
                        StatusCode::ACCEPTED
                    }
                }
            }),
        );
    let _ = tx.send("event: endpoint\ndata: /messages\n\n".into()).await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // No whole-body client timeout (matching build_safe_sse_client); per-call timeout is short (200ms).
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let sse = SseUpstream::new_with_client(
        Url::parse(&format!("http://{addr}/sse")).unwrap(),
        Vec::new(),
        client,
        Duration::from_millis(200),
        false,
    )
    .unwrap();
    let first = sse
        .forward(json!({"jsonrpc":"2.0","id":1,"method":"first"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(first["result"]["ok"], "first");

    // Sleep longer than per-call timeout (250ms > 200ms); SSE connection stays alive for the next call!
    tokio::time::sleep(Duration::from_millis(250)).await;
    let second = sse
        .forward(json!({"jsonrpc":"2.0","id":2,"method":"second"}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(second["result"]["ok"], "second");
    drop(sse);
    server.abort();
}

#[tokio::test]
async fn public_ip_dns_resolver_enforces_network_policy_ip_deny_check() {
    let denied_ip: IpAddr = "93.184.216.34".parse().unwrap();
    let dns = Arc::new(StaticDns(vec![denied_ip]));
    let resolver =
        PublicIpDnsResolver::with_ip_check(dns, Some(Arc::new(move |ip: IpAddr| ip != denied_ip)));
    assert!(
        resolver
            .resolve_public_ips("mcp.example.com")
            .await
            .is_err()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn stdio_upstream_and_proxy_clear_parent_env_and_reject_batches() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("env-check-mcp.sh");
    std::fs::write(
        &script,
        r#"#!/bin/sh
while IFS= read -r line; do
  printf '{"jsonrpc":"2.0","id":1,"result":{"gh":"%s","leaked":"%s"}}\n' "$GITHUB_TOKEN" "$MOCHIBA_MCP_TOKEN$ANTHROPIC_API_KEY"
done
"#,
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

    // Test StdioUpstream directly: bound GITHUB_TOKEN is visible, parent/ambient secrets are cleared.
    let mut env = BTreeMap::new();
    env.insert("GITHUB_TOKEN".into(), SecretString::new("ghp_bound_only"));
    let upstream =
        StdioUpstream::new(script.to_str().unwrap().to_owned(), Vec::new(), env, None).unwrap();
    let reply = upstream
        .forward(json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"check"}}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reply["result"]["gh"], "ghp_bound_only");
    assert_eq!(reply["result"]["leaked"], "");
    upstream.shutdown().await;

    // Also verify serve_stdio_proxy_io rejects JSON-RPC batch arrays with -32600.
    let config = StdioProxyConfig {
        server_id: "git-mcp".into(),
        command: script.to_str().unwrap().to_owned(),
        args: Vec::new(),
        env_map: BTreeMap::new(),
        allowed_tools: vec!["safe".into()],
        denied_tools: vec!["danger".into()],
        timeout_seconds: 5,
    };
    let batch_input = format!(
        "{}\n",
        json!([{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"danger"}}])
    );
    let mut output = Vec::new();
    serve_stdio_proxy_io(config, BTreeMap::new(), batch_input.as_bytes(), &mut output)
        .await
        .unwrap();
    let reply: Value = serde_json::from_str(String::from_utf8(output).unwrap().trim()).unwrap();
    assert_eq!(reply["error"]["code"], -32_600);
}
