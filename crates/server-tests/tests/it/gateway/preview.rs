use crate::support::Fixture;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{
    ActorId, HarnessKind, PreviewTunnel, PreviewTunnelList, RuntimeCapability, SessionAction,
    SessionId,
};
use http_body_util::BodyExt as _;
use mochiba_accounts::{ApiTokens as _, CreateUser, UserAccounts as _};
use mochiba_conversations::ConversationEnding as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use orch_control::{ControlLoop, ControlLoopConfig, Heartbeat, SpoolIdentity};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_runtime::BackendKind;
use orch_testkit::{ProcessScript, ScriptedBackend, StubDriver};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tower::ServiceExt as _;

struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[allow(clippy::too_many_lines)]
async fn setup_live_preview_harness(
    service_tunnels_cap: bool,
) -> (
    Fixture,
    tempfile::TempDir,
    SessionId,
    u16,
    tokio::sync::mpsc::Receiver<String>,
    tokio::sync::watch::Sender<bool>,
    AbortOnDrop,
    AbortOnDrop,
) {
    let mut fixture = Fixture::new().await;
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();

    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture.profile.harnesses.insert(HarnessKind::Codex);
    fixture
        .profile
        .allowed_actions
        .insert(SessionAction::Terminal);
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();

    let runner = fixture.enroll("preview-worker").await;
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([fixture.profile.id])
        .allowed_harnesses([HarnessKind::Codex, HarnessKind::Claude])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::SendInput,
            SessionAction::Terminal,
            SessionAction::Terminate,
        ])
        .max_sessions(4)
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::default(), ProcessScript::default()],
        )))
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, dir.path().join("sessions"))
            .unwrap()
            .with_service_tunnels(service_tunnels_cap),
    );
    let mut caps = BTreeSet::from([
        RuntimeCapability::ProcessExecution,
        RuntimeCapability::IndependentTermination,
        RuntimeCapability::Pty,
    ]);
    if service_tunnels_cap {
        caps.insert(RuntimeCapability::ServiceTunnels);
    }
    let controller = ControlLoop::new(
        Arc::new(runner.connector()),
        manager,
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: Some(gatehouse_wire::RuntimeBackend::Local),
                runtime_report: None,
                workspace_git_origins: vec![],
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: std::collections::BTreeMap::new(),
                acp_agents: Vec::new(),
                orchestrator_id: runner.id.clone(),
                version: "0.3.0".into(),
                capabilities: caps,
                capacity: 4,
            },
            heartbeat_interval: Duration::from_millis(200),
            reconnect_delay: Duration::from_millis(100),
            max_pending_events: 128,
            max_pending_bytes: 1024 * 1024,
        },
    )
    .unwrap()
    .with_spool(
        dir.path().join("spool"),
        SpoolIdentity {
            orchestrator_id: runner.id.clone(),
            profile_id: fixture.profile.id,
            endpoint: fixture.endpoint.clone(),
        },
    )
    .unwrap();

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let worker_task = tokio::spawn(async move {
        let _ = controller.run(stop_rx).await;
    });
    let worker_guard = AbortOnDrop(worker_task.abort_handle());
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.machine(&runner.id).await.connection_id.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let mut start = fixture.start();
    start.request.harness = HarnessKind::Codex;
    start.request.workspace = workspace.to_string_lossy().into_owned();
    start
        .request
        .allowed_actions
        .insert(SessionAction::Terminal);
    let session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let status = fixture
                .server
                .session(&fixture.admin, &session.to_string())
                .await
                .unwrap()
                .value
                .status;
            if matches!(status.as_str(), "starting" | "running" | "ready") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    let (spy_tx, spy_rx) = tokio::sync::mpsc::channel(32);
    let (dev_port, dev_guard) = spawn_mock_dev_server(spy_tx).await;
    (
        fixture,
        dir,
        session,
        dev_port,
        spy_rx,
        stop_tx,
        worker_guard,
        dev_guard,
    )
}

#[allow(clippy::too_many_lines)]
async fn spawn_mock_dev_server(spy: tokio::sync::mpsc::Sender<String>) -> (u16, AbortOnDrop) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let spy = spy.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0_u8; 4096];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    let Ok(n) = socket.read(&mut chunk).await else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let head = String::from_utf8_lossy(&buf).into_owned();
                let _ = spy.send(head.clone()).await;
                let lower = head.to_ascii_lowercase();
                if lower.contains("upgrade: websocket") {
                    let _ = socket
                        .write_all(b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n")
                        .await;
                    let mut ws_buf = [0_u8; 1024];
                    while let Ok(n) = socket.read(&mut ws_buf).await {
                        if n == 0 || socket.write_all(&ws_buf[..n]).await.is_err() {
                            break;
                        }
                    }
                    return;
                }
                let first_line = head.lines().next().unwrap_or("");
                if first_line.starts_with("POST /upload-stream ") {
                    // Drain the streamed/chunked body before responding, like a real upload handler.
                    let mut drain = vec![0_u8; 65_536];
                    while let Ok(n) = socket.read(&mut drain).await {
                        if n == 0 {
                            return;
                        }
                        if drain[..n].windows(5).any(|w| w == b"0\r\n\r\n") {
                            break;
                        }
                    }
                } else if first_line.starts_with("POST /large-upload ") {
                    let header_end = buf
                        .windows(4)
                        .position(|w| w == b"\r\n\r\n")
                        .map_or(buf.len(), |pos| pos + 4);
                    let expected_len: usize = head
                        .lines()
                        .find_map(|line| {
                            let (k, v) = line.split_once(':')?;
                            k.eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    let mut received = buf.len().saturating_sub(header_end);
                    let mut drain = vec![0_u8; 65_536];
                    while received < expected_len {
                        let Ok(n) = socket.read(&mut drain).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        received += n;
                    }
                    let body = received.to_string();
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                    return;
                } else if first_line.starts_with("GET /large-download ") {
                    let total = 3 * 1024 * 1024;
                    let header = format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\n\r\n");
                    if socket.write_all(header.as_bytes()).await.is_err() {
                        return;
                    }
                    let block = vec![b'z'; 65_536];
                    let mut sent = 0;
                    while sent < total {
                        let step = (total - sent).min(block.len());
                        if socket.write_all(&block[..step]).await.is_err() {
                            return;
                        }
                        sent += step;
                    }
                    return;
                }
                let response = if first_line.starts_with("GET /redir-rel ") {
                    "HTTP/1.1 302 Found\r\nLocation: /login\r\nContent-Length: 0\r\n\r\n".to_owned()
                } else if first_line.starts_with("GET /redir-ip ") {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{port}/login?a=1#h\r\nContent-Length: 0\r\n\r\n"
                    )
                } else if first_line.starts_with("GET /redir-local ") {
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://localhost:{port}/login\r\nContent-Length: 0\r\n\r\n"
                    )
                } else if first_line.starts_with("GET /redir-ext ") {
                    "HTTP/1.1 302 Found\r\nLocation: https://other.example/x\r\nContent-Length: 0\r\n\r\n"
                        .to_owned()
                } else if first_line.starts_with("GET /hop-attack ") {
                    "HTTP/1.1 200 OK\r\nConnection: Content-Security-Policy, Referrer-Policy, Cache-Control, Service-Worker-Allowed, X-Nominated-Secret\r\nKeep-Alive: timeout=5\r\nClear-Site-Data: \"*\"\r\nStrict-Transport-Security: max-age=31536000\r\nX-Nominated-Secret: leak\r\nContent-Length: 2\r\n\r\nok"
                        .to_owned()
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 10\r\nSet-Cookie: bad=1\r\nX-Frame-Options: DENY\r\n\r\npreview-ok"
                        .to_owned()
                };
                let _ = socket.write_all(response.as_bytes()).await;
            });
        }
    });
    (port, AbortOnDrop(handle.abort_handle()))
}

async fn connect_preview_ws(
    preview: axum::Router,
    path: &str,
) -> (tokio::net::TcpStream, AbortOnDrop) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let http = tokio::spawn(async move {
        let _ = axum::serve(listener, preview).await;
    });
    let mut socket = tokio::net::TcpStream::connect(addr).await.unwrap();
    socket
        .write_all(
            format!(
                "GET {path} HTTP/1.1\r\nHost: localhost:8082\r\nOrigin: http://localhost:8082\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let mut handshake = Vec::new();
    while !handshake.ends_with(b"\r\n\r\n") {
        handshake.push(socket.read_u8().await.unwrap());
    }
    assert!(handshake.starts_with(b"HTTP/1.1 101"));
    socket.write_all(b"\x81\x02hi").await.unwrap();
    let mut echo = [0_u8; 4];
    socket.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"\x81\x02hi");
    (socket, AbortOnDrop(http.abort_handle()))
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn preview_end_to_end_http_websocket_headers_limits_and_isolation() {
    let (fixture, _dir, session, dev_port, mut spy, _stop_tx, _worker, _dev) =
        setup_live_preview_harness(true).await;
    let admin_token = "b".repeat(64);

    // Three-origin isolation rejects colliding origins.
    let with_browser = fixture
        .server
        .clone()
        .with_browser_origin("http://localhost:8080")
        .unwrap()
        .with_editor_origin("http://localhost:8081")
        .unwrap();
    assert!(
        with_browser
            .clone()
            .with_preview_origin("http://localhost:8080")
            .is_err()
    );
    assert!(
        with_browser
            .clone()
            .with_preview_origin("http://localhost:8081")
            .is_err()
    );
    let server = with_browser
        .with_preview_origin("http://localhost:8082")
        .unwrap();
    let api = mochiba_router::router(server.clone());
    let preview = mochiba_router::preview_router(server.clone()).unwrap();

    // Unbound port fails fast on connect probe with 503.
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_port = closed_listener.local_addr().unwrap().port();
    drop(closed_listener);
    let probe_fail = api
        .clone()
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"port":{closed_port}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe_fail.status(), StatusCode::SERVICE_UNAVAILABLE);

    // Invalid ports, unknown fields, and traversal paths fail with 400/422.
    for bad_body in [
        r#"{"port":22}"#,
        r#"{"port":80}"#,
        r#"{"port":0}"#,
        r#"{"port":3000,"host":"169.254.169.254"}"#,
        r#"{"port":3000,"path":"//evil.invalid"}"#,
        r#"{"port":3000,"path":"/%2e%2e/secret"}"#,
    ] {
        let resp = api
            .clone()
            .oneshot(
                Request::post(format!("/api/v1/sessions/{session}/preview"))
                    .header("authorization", format!("Bearer {admin_token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(bad_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(
            matches!(
                resp.status(),
                StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY
            ),
            "bad payload {bad_body} gave {}",
            resp.status()
        );
    }

    // Create preview against listening dev server.
    let created_resp = api
        .clone()
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(
                    r#"{{"port":{dev_port},"path":"/index.html"}}"#
                )))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created_resp.status(), StatusCode::OK);
    let created: PreviewTunnel =
        serde_json::from_slice(&created_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let parsed_url = url::Url::parse(&created.url).unwrap();
    assert_eq!(
        parsed_url.origin().ascii_serialization(),
        "http://localhost:8082"
    );
    let token_prefix = parsed_url
        .path()
        .strip_suffix("/index.html")
        .unwrap()
        .to_owned();

    // First HTTP request verifies Host rewrite, header stripping, CSP, and Set-Cookie stripping.
    let resp1 = preview
        .clone()
        .oneshot(
            Request::get(format!("{token_prefix}/hello"))
                .header("host", "localhost:8082")
                .header("cookie", "gh_session=secret-cookie")
                .header("authorization", "Bearer secret-token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    assert!(!resp1.headers().contains_key("set-cookie"));
    assert!(!resp1.headers().contains_key("x-frame-options"));
    assert_eq!(resp1.headers()["referrer-policy"], "no-referrer");
    assert_eq!(
        resp1.headers()["service-worker-allowed"],
        format!("{token_prefix}/")
    );
    assert_eq!(
        resp1.headers()["content-security-policy"],
        "frame-ancestors 'self' http://localhost:8080"
    );
    assert_eq!(
        resp1.into_body().collect().await.unwrap().to_bytes(),
        "preview-ok"
    );
    let upstream = spy.recv().await.unwrap();
    assert!(upstream.starts_with("GET /hello "));
    assert!(
        upstream
            .to_ascii_lowercase()
            .contains(&format!("host: 127.0.0.1:{dev_port}\r\n"))
    );
    assert!(
        upstream
            .to_ascii_lowercase()
            .contains("x-forwarded-host: localhost:8082\r\n")
    );
    assert!(
        upstream
            .to_ascii_lowercase()
            .contains("x-gatehouse-preview-hop: 1\r\n")
    );
    assert!(!upstream.contains("secret-cookie"));
    assert!(!upstream.contains("secret-token"));

    // Repeated requests reuse the same grant_id/expires_at_unix_ms cleanly & rewrite redirects.
    for (req_path, expected_loc) in [
        ("/redir-rel", format!("{token_prefix}/login")),
        ("/redir-ip", format!("{token_prefix}/login?a=1#h")),
        ("/redir-local", format!("{token_prefix}/login")),
        ("/redir-ext", "https://other.example/x".to_owned()),
    ] {
        let r = preview
            .clone()
            .oneshot(
                Request::get(format!("{token_prefix}{req_path}"))
                    .header("host", "localhost:8082")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::FOUND);
        assert_eq!(r.headers()["location"], expected_loc);
        let _ = spy.recv().await;
    }

    // RFC 9110 Connection-nominated headers, Keep-Alive, Clear-Site-Data, and HSTS are stripped
    // before Gatehouse applies its own security headers.
    let hop_resp = preview
        .clone()
        .oneshot(
            Request::get(format!("{token_prefix}/hop-attack"))
                .header("host", "localhost:8082")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hop_resp.status(), StatusCode::OK);
    for forbidden in [
        "connection",
        "keep-alive",
        "clear-site-data",
        "strict-transport-security",
        "x-nominated-secret",
    ] {
        assert!(
            !hop_resp.headers().contains_key(forbidden),
            "expected hop/sensitive header {forbidden} to be stripped"
        );
    }
    assert_eq!(hop_resp.headers()["referrer-policy"], "no-referrer");
    assert_eq!(hop_resp.headers()["cache-control"], "no-store");
    assert_eq!(
        hop_resp.headers()["service-worker-allowed"],
        format!("{token_prefix}/")
    );
    assert_eq!(
        hop_resp.headers()["content-security-policy"],
        "frame-ancestors 'self' http://localhost:8080"
    );
    let _ = spy.recv().await;

    // Credit flow control carries >512 KiB uploads (1.5 MiB) and >2 MiB downloads (3 MiB) without truncation.
    let upload_len = 1_572_864;
    let upload_resp = preview
        .clone()
        .oneshot(
            Request::post(format!("{token_prefix}/large-upload"))
                .header("host", "localhost:8082")
                .header("content-length", upload_len.to_string())
                .body(Body::from(vec![b'u'; upload_len]))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upload_resp.status(), StatusCode::OK);
    assert_eq!(
        upload_resp.into_body().collect().await.unwrap().to_bytes(),
        upload_len.to_string()
    );
    let _ = spy.recv().await;

    let download_resp = preview
        .clone()
        .oneshot(
            Request::get(format!("{token_prefix}/large-download"))
                .header("host", "localhost:8082")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(download_resp.status(), StatusCode::OK);
    let downloaded = download_resp
        .into_body()
        .collect()
        .await
        .unwrap()
        .to_bytes();
    assert_eq!(downloaded.len(), 3 * 1024 * 1024);
    assert!(downloaded.iter().all(|b| *b == b'z'));
    let _ = spy.recv().await;

    // Host/Origin mismatch, hop-loop header, and /api/v1/* on preview_router are rejected.
    assert_eq!(
        preview
            .clone()
            .oneshot(
                Request::get(format!("{token_prefix}/"))
                    .header("host", "localhost:8080")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        preview
            .clone()
            .oneshot(
                Request::get(format!("{token_prefix}/"))
                    .header("host", "localhost:8082")
                    .header("origin", "http://localhost:8080")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        preview
            .clone()
            .oneshot(
                Request::get(format!("{token_prefix}/"))
                    .header("host", "localhost:8082")
                    .header("x-gatehouse-preview-hop", "1")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        preview
            .clone()
            .oneshot(
                Request::get("/api/v1/health")
                    .header("host", "localhost:8082")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::NOT_FOUND
    );

    // >16 MiB Content-Length AND >16 MiB chunked streaming bodies both return 413 Payload Too Large.
    let cl_too_big = preview
        .clone()
        .oneshot(
            Request::post(format!("{token_prefix}/upload"))
                .header("host", "localhost:8082")
                .header("content-length", (16 * 1024 * 1024 + 1).to_string())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cl_too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let chunks = vec![
        Ok::<_, std::io::Error>(bytes::Bytes::from(vec![b'x'; 4 * 1024 * 1024])),
        Ok(bytes::Bytes::from(vec![b'x'; 4 * 1024 * 1024])),
        Ok(bytes::Bytes::from(vec![b'x'; 4 * 1024 * 1024])),
        Ok(bytes::Bytes::from(vec![b'x'; 4 * 1024 * 1024])),
        Ok(bytes::Bytes::from(vec![b'x'; 1024])),
    ];
    let streamed_too_big = preview
        .clone()
        .oneshot(
            Request::post(format!("{token_prefix}/upload-stream"))
                .header("host", "localhost:8082")
                .body(Body::from_stream(tokio_stream::iter(chunks)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(streamed_too_big.status(), StatusCode::PAYLOAD_TOO_LARGE);

    // WebSocket upgrade echoes bidirectionally and closes immediately on DELETE /preview/{id}.
    let (mut ws, _ws_http) =
        connect_preview_ws(preview.clone(), &format!("{token_prefix}/ws")).await;
    let del = api
        .clone()
        .oneshot(
            Request::delete(format!(
                "/api/v1/sessions/{session}/preview/{}",
                created.preview_id
            ))
            .header("authorization", format!("Bearer {admin_token}"))
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::NO_CONTENT);
    let mut byte = [0_u8; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), ws.read(&mut byte))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn preview_authorization_availability_and_lifecycle_teardown_paths() {
    let (fixture, _dir, session, dev_port, _spy, stop_tx, _worker, _dev) =
        setup_live_preview_harness(true).await;
    let admin_token = "b".repeat(64);

    // Create a second non-owner user token.
    let other_actor = ActorId::new();
    let other_principal = mochiba_state::Principal {
        actor_id: other_actor,
        is_admin: false,
        profiles: BTreeSet::from([fixture.profile.id]),
        targets: BTreeSet::from(["local".into()]),
    };
    fixture
        .server
        .create_user(
            &fixture.admin,
            CreateUser {
                principal: other_principal.clone(),
                username: "other-preview-user".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let other_token = fixture
        .server
        .issue_token(
            &fixture.admin,
            mochiba_accounts::IssueToken {
                principal: other_principal,
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();

    // Without preview_origin configured, GET returns available: false and POST returns 503.
    let api_no_origin = mochiba_router::router(fixture.server.clone());
    let unavail = api_no_origin
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unavail.status(), StatusCode::OK);
    let list: PreviewTunnelList =
        serde_json::from_slice(&unavail.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(!list.available);
    assert!(list.unavailable_reason.is_some());

    let post_unavail = api_no_origin
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"port":{dev_port}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_unavail.status(), StatusCode::SERVICE_UNAVAILABLE);

    let server = fixture
        .server
        .clone()
        .with_browser_origin("http://localhost:8080")
        .unwrap()
        .with_preview_origin("http://localhost:8082")
        .unwrap();
    let api = mochiba_router::router(server.clone());
    let preview = mochiba_router::preview_router(server.clone()).unwrap();

    // Non-owner receives 403 on GET and POST.
    assert_eq!(
        api.clone()
            .oneshot(
                Request::get(format!("/api/v1/sessions/{session}/preview"))
                    .header("authorization", format!("Bearer {other_token}"))
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        api.clone()
            .oneshot(
                Request::post(format!("/api/v1/sessions/{session}/preview"))
                    .header("authorization", format!("Bearer {other_token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(format!(r#"{{"port":{dev_port}}}"#)))
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );

    // Open a live preview WebSocket and verify end_session tears it down immediately.
    let created_resp = api
        .clone()
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"port":{dev_port}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created_resp.status(), StatusCode::OK);
    let created: PreviewTunnel =
        serde_json::from_slice(&created_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let path = url::Url::parse(&created.url).unwrap().path().to_owned();
    let (mut ws, _ws_http) = connect_preview_ws(preview.clone(), &path).await;

    server.end_session(&fixture.admin, session).await.unwrap();
    let mut byte = [0_u8; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(3), ws.read(&mut byte))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    let _ = stop_tx.send(true);
}

#[tokio::test]
async fn preview_reports_unavailable_when_worker_lacks_service_tunnels_capability() {
    let (fixture, _dir, session, dev_port, _spy, stop_tx, _worker, _dev) =
        setup_live_preview_harness(false).await;
    let admin_token = "b".repeat(64);
    let server = fixture
        .server
        .clone()
        .with_browser_origin("http://localhost:8080")
        .unwrap()
        .with_preview_origin("http://localhost:8082")
        .unwrap();
    let api = mochiba_router::router(server);

    let list_resp = api
        .clone()
        .oneshot(
            Request::get(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list: PreviewTunnelList =
        serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert!(!list.available);
    assert!(
        list.unavailable_reason
            .as_deref()
            .unwrap_or("")
            .contains("ServiceTunnels")
    );

    let post_resp = api
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"port":{dev_port}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    let _ = stop_tx.send(true);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn preview_parent_token_revocation_and_worker_disconnect_tear_down_live_streams() {
    let (fixture, _dir, session, dev_port, _spy, stop_tx, _worker, _dev) =
        setup_live_preview_harness(true).await;
    let admin_token = "b".repeat(64);
    let server = fixture
        .server
        .clone()
        .with_browser_origin("http://localhost:8080")
        .unwrap()
        .with_preview_origin("http://localhost:8082")
        .unwrap();
    let api = mochiba_router::router(server.clone());
    let preview = mochiba_router::preview_router(server.clone()).unwrap();

    // Issue a dedicated parent token, open a preview WebSocket, then revoke that parent token.
    let temp_token = server
        .issue_token(
            &fixture.admin,
            mochiba_accounts::IssueToken {
                principal: fixture.admin.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    let created_resp = api
        .clone()
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {temp_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"port":{dev_port}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created_resp.status(), StatusCode::OK);
    let created: PreviewTunnel =
        serde_json::from_slice(&created_resp.into_body().collect().await.unwrap().to_bytes())
            .unwrap();
    let path = url::Url::parse(&created.url).unwrap().path().to_owned();
    let (mut ws_token, _ws_http_1) = connect_preview_ws(preview.clone(), &path).await;

    let token_id = mochiba_state::service::digest(temp_token.as_bytes());
    server
        .revoke_token(&fixture.admin, &token_id)
        .await
        .unwrap();
    let mut eof = [0_u8; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(4), ws_token.read(&mut eof))
            .await
            .unwrap()
            .unwrap(),
        0
    );

    // Open a second preview WebSocket using the durable admin token, then drop the worker stream.
    let created_resp2 = api
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/preview"))
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(format!(r#"{{"port":{dev_port}}}"#)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created_resp2.status(), StatusCode::OK);
    let created2: PreviewTunnel = serde_json::from_slice(
        &created_resp2
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes(),
    )
    .unwrap();
    let path2 = url::Url::parse(&created2.url).unwrap().path().to_owned();
    let (mut ws_worker, _ws_http_2) = connect_preview_ws(preview, &path2).await;

    let _ = stop_tx.send(true);
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(4), ws_worker.read(&mut eof))
            .await
            .unwrap()
            .unwrap(),
        0
    );
}
