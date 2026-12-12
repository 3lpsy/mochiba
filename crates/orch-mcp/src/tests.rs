use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use axum::{Json, Router, extract::State, http::StatusCode, routing::post};
use gatehouse_wire::{
    AgentToolKind, AgentToolRpcRequest, AgentToolRpcResponse, AgentToolTokenRefreshResponse,
};
use orch_runtime::SecretString;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use url::Url;

use crate::protocol::{JsonRpcRequest, handle_jsonrpc_message, parse_request};
use crate::transport::{serve_stdio_io, start_loopback_http_bridge, start_uds_http_bridge};
use crate::{AgentToolUpstream, DirectGatehouseUpstream, McpError, TcpMcpUpstream, UdsUpstream};

struct MockUpstream {
    tools: Vec<AgentToolKind>,
}

#[async_trait]
impl AgentToolUpstream for MockUpstream {
    async fn list_tools(&self) -> Result<Vec<AgentToolKind>, McpError> {
        Ok(self.tools.clone())
    }

    async fn call_tool(
        &self,
        tool: AgentToolKind,
        arguments: Value,
    ) -> Result<AgentToolRpcResponse, McpError> {
        if !self.tools.contains(&tool) {
            return Ok(AgentToolRpcResponse::CallResult {
                is_error: true,
                content: json!({ "error": "denied" }),
            });
        }
        Ok(AgentToolRpcResponse::CallResult {
            is_error: false,
            content: json!({ "tool": tool.mcp_name(), "args": arguments }),
        })
    }
}

#[tokio::test]
async fn mcp_protocol_initialize_list_call_and_frame_cap() {
    let upstream = MockUpstream {
        tools: vec![AgentToolKind::ListSessions],
    };
    let init = handle_jsonrpc_message(
        &upstream,
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "initialize".into(),
            params: Some(json!({ "protocolVersion": "2025-03-26" })),
        },
    )
    .await
    .expect("init response");
    assert_eq!(init.result.unwrap()["protocolVersion"], "2025-03-26");

    // Notification returns None.
    assert!(
        handle_jsonrpc_message(
            &upstream,
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: None,
                method: "notifications/initialized".into(),
                params: None,
            }
        )
        .await
        .is_none()
    );

    // tools/list returns only authorized tools.
    let list = handle_jsonrpc_message(
        &upstream,
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "tools/list".into(),
            params: None,
        },
    )
    .await
    .expect("list");
    let tools = list.result.unwrap()["tools"].as_array().unwrap().clone();
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0]["name"], "mochiba_list_sessions");

    // Frame > 256 KiB rejected.
    let huge = vec![b' '; 256 * 1024 + 10];
    assert!(matches!(parse_request(&huge), Err(McpError::FrameTooLarge)));
}

#[tokio::test]
async fn uds_and_loopback_bridges_auth_roundtrip_and_cleanup() {
    let upstream = Arc::new(MockUpstream {
        tools: vec![AgentToolKind::ListSessions, AgentToolKind::ReadSessionFiles],
    });
    let token = SecretString::new("a".repeat(64));

    // Loopback HTTP round-trip + wrong token 401.
    let mut http_handle = start_loopback_http_bridge(upstream.clone(), token.clone())
        .await
        .expect("loopback bridge");
    let url = Url::parse(&format!("http://{}/mcp", http_handle.local_addr().unwrap())).unwrap();
    let bad = TcpMcpUpstream::new(url.clone(), SecretString::new("b".repeat(64))).unwrap();
    assert!(matches!(
        bad.list_tools().await,
        Err(McpError::Unauthorized)
    ));

    let good = TcpMcpUpstream::new(url, token.clone()).unwrap();
    let tools = good.list_tools().await.expect("list via loopback");
    assert_eq!(tools.len(), 2);
    http_handle.shutdown().await;

    // UDS round-trip + socket cleanup on drop (short tempdir stays under SUN_LEN).
    let dir = if std::env::temp_dir().as_os_str().len() > 24 {
        tempfile::Builder::new()
            .prefix("m-")
            .tempdir_in("/tmp")
            .unwrap_or_else(|_| tempfile::tempdir().expect("tempdir"))
    } else {
        tempfile::tempdir().expect("tempdir")
    };
    let sock = dir.path().join("bridge.sock");
    {
        let _uds_handle = start_uds_http_bridge(sock.clone(), upstream, token.clone())
            .await
            .expect("uds bridge");
        assert!(sock.exists());
        let client = UdsUpstream::new(sock.clone(), token);
        let tools = client.list_tools().await.expect("list via uds");
        assert_eq!(tools.len(), 2);
        let res = client
            .call_tool(AgentToolKind::ListSessions, json!({}))
            .await
            .expect("call via uds");
        assert!(matches!(
            res,
            AgentToolRpcResponse::CallResult {
                is_error: false,
                ..
            }
        ));
    }
    assert!(!sock.exists(), "UDS socket must be removed on Drop");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn direct_https_upstream_rotates_proactively_with_authenticated_refresh() {
    #[derive(Clone)]
    struct FakeGatehouse {
        refreshes: Arc<AtomicUsize>,
        initial_token: String,
        rotated_token: String,
    }
    let state = FakeGatehouse {
        refreshes: Arc::new(AtomicUsize::new(0)),
        initial_token: "1".repeat(64),
        rotated_token: "2".repeat(64),
    };
    let app = Router::new()
        .route(
            "/api/v1/agent-tools/rpc",
            post(
                |State(st): State<FakeGatehouse>,
                 headers: axum::http::HeaderMap,
                 Json(_req): Json<AgentToolRpcRequest>| async move {
                    let expected = format!("Bearer {}", st.rotated_token);
                    let got = headers
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok());
                    if got != Some(expected.as_str()) {
                        return (StatusCode::UNAUTHORIZED, Json(json!({})));
                    }
                    (
                        StatusCode::OK,
                        Json(
                            serde_json::to_value(AgentToolRpcResponse::Tools {
                                tools: vec![AgentToolKind::ListSessions],
                            })
                            .unwrap(),
                        ),
                    )
                },
            ),
        )
        .route(
            "/api/v1/agent-tools/refresh",
            post(
                |State(st): State<FakeGatehouse>, headers: axum::http::HeaderMap| async move {
                    let got = headers
                        .get(axum::http::header::AUTHORIZATION)
                        .and_then(|v| v.to_str().ok());
                    let expected_initial = format!("Bearer {}", st.initial_token);
                    let expected_rotated = format!("Bearer {}", st.rotated_token);
                    if got != Some(expected_initial.as_str())
                        && got != Some(expected_rotated.as_str())
                    {
                        return (StatusCode::UNAUTHORIZED, Json(json!({})));
                    }
                    st.refreshes.fetch_add(1, Ordering::SeqCst);
                    (
                        StatusCode::OK,
                        Json(
                            serde_json::to_value(AgentToolTokenRefreshResponse {
                                token: st.rotated_token,
                                expires_at_unix_seconds: 9_999_999_999,
                            })
                            .unwrap(),
                        ),
                    )
                },
            ),
        )
        .with_state(state.clone());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Set initial_expires_at to now + 1 so proactive background rotation triggers immediately!
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let upstream = DirectGatehouseUpstream::new(
        &Url::parse(&format!("http://{addr}")).unwrap(),
        SecretString::new("1".repeat(64)),
        None,
        Some(now + 1),
    )
    .unwrap();
    for _ in 0..20 {
        if state.refreshes.load(Ordering::SeqCst) >= 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(state.refreshes.load(Ordering::SeqCst) >= 1);
    let tools = upstream.list_tools().await.expect("rotated list_tools");
    assert_eq!(tools, vec![AgentToolKind::ListSessions]);

    // Invalid/expired bearer token is rejected on /refresh.
    let bad = DirectGatehouseUpstream::new(
        &Url::parse(&format!("http://{addr}")).unwrap(),
        SecretString::new("9".repeat(64)),
        None,
        None,
    )
    .unwrap();
    assert!(matches!(
        bad.rotate_token().await,
        Err(crate::McpError::Unauthorized)
    ));
    task.abort();
}

#[tokio::test]
async fn stdio_loop_emits_only_jsonrpc_lines_and_bounds_oversized_frames() {
    let upstream = MockUpstream {
        tools: vec![AgentToolKind::ListSessions],
    };
    let oversized = format!(
        "{}\n",
        "x".repeat(crate::protocol::MAX_REQUEST_BYTES + 4_096)
    );
    let input = format!(
        "{oversized}{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}}\n{{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}}\n"
    );
    let mut output = Vec::new();
    serve_stdio_io(&upstream, input.as_bytes(), &mut output)
        .await
        .expect("stdio");
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 3);
    let err_line: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(err_line["error"]["code"], crate::protocol::PARSE_ERROR);
    let first: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(first["id"], 1);
    let second: Value = serde_json::from_str(lines[2]).unwrap();
    assert_eq!(
        second["result"]["tools"][0]["name"],
        "mochiba_list_sessions"
    );
}

#[test]
fn host_and_origin_validation_rejects_duplicate_host_and_non_ascii() {
    use crate::transport::http::is_valid_host_and_origin;
    use axum::http::{HeaderMap, HeaderValue, header};

    let mut duplicate = HeaderMap::new();
    duplicate.append(header::HOST, HeaderValue::from_static("localhost:1234"));
    duplicate.append(header::HOST, HeaderValue::from_static("evil.example"));
    assert!(!is_valid_host_and_origin(&duplicate));

    let mut bad_host = HeaderMap::new();
    bad_host.insert(
        header::HOST,
        HeaderValue::from_bytes(&[0xff, 0xfe]).unwrap(),
    );
    assert!(!is_valid_host_and_origin(&bad_host));

    let mut bad_origin = HeaderMap::new();
    bad_origin.insert(header::ORIGIN, HeaderValue::from_bytes(&[0xff]).unwrap());
    assert!(!is_valid_host_and_origin(&bad_origin));

    let mut valid = HeaderMap::new();
    valid.insert(header::HOST, HeaderValue::from_static("127.0.0.1:8080"));
    valid.insert(
        header::ORIGIN,
        HeaderValue::from_static("http://localhost:3000"),
    );
    assert!(is_valid_host_and_origin(&valid));
}

#[test]
fn direct_upstream_validates_ca_pem_base64() {
    let url = Url::parse("https://gatehouse.invalid").unwrap();
    assert!(
        DirectGatehouseUpstream::new_with_ca_pem(
            &url,
            SecretString::new("a".repeat(64)),
            None,
            Some("not-valid-base64!!!"),
            None,
        )
        .is_err()
    );
}
