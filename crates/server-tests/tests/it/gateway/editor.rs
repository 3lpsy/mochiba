use crate::support::{Fixture, event, expect_ack, receive, report_success};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{EditorEvent, EditorOperation, HarnessEvent, SessionAction};
use http_body_util::BodyExt;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use orch_control::{ClientMessage, ServerMessage};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tower::ServiceExt;

#[tokio::test]
async fn editor_http_websocket_relay_strips_credentials_and_rechecks_grants() {
    let mut fixture = Fixture::new().await;
    grant_editor(&mut fixture).await;
    let runner = fixture.enroll("editor-worker").await;
    let mut connection = runner.connect(0).await;
    let start = fixture.start();
    let session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    receive(connection.as_mut()).await.unwrap();
    report_success(connection.as_mut(), 1).await;
    let mut ready = event(session, 1);
    ready.event = HarnessEvent::Status {
        status: gatehouse_wire::SessionStatus::Ready,
    };
    connection
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: ready,
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 1).await;
    let (spy, mut captured) = tokio::sync::mpsc::channel(16);
    let worker = mock_worker(connection, spy);
    let server = fixture
        .server
        .clone()
        .with_browser_origin("http://localhost:8080")
        .unwrap()
        .with_editor_origin("http://localhost:8081")
        .unwrap();
    let api = mochiba_router::router(server.clone());
    let url = launch_editor(api.clone(), session, &"b".repeat(64)).await;
    assert_eq!(
        url,
        launch_editor(api.clone(), session, &"b".repeat(64)).await
    );
    let editor = mochiba_router::editor_router(server.clone()).unwrap();
    let request = || {
        Request::get(format!("{}static/editor.js", url.path()))
            .header("host", "localhost:8081")
            .header("cookie", "gh_session=control-secret")
            .header("authorization", "Bearer control-secret")
            .body(Body::empty())
            .unwrap()
    };
    let response = editor.clone().oneshot(request()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("set-cookie"));
    assert_eq!(response.headers()["service-worker-allowed"], url.path());
    assert_eq!(
        response.into_body().collect().await.unwrap().to_bytes(),
        "editor-assets"
    );
    let upstream = captured.recv().await.unwrap();
    assert!(upstream.starts_with("GET /static/editor.js "));
    assert!(!upstream.contains("control-secret"));
    let wrong_origin = editor
        .clone()
        .oneshot(
            Request::get(url.path())
                .header("host", "localhost:8081")
                .header("origin", "http://localhost:8080")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(wrong_origin.status(), StatusCode::FORBIDDEN);
    let (mut socket, http) = websocket(editor.clone(), url.path()).await;
    fixture
        .profile
        .allowed_actions
        .remove(&SessionAction::WriteFiles);
    server
        .put_profile(&fixture.admin, Some(2), fixture.profile.clone())
        .await
        .unwrap();
    assert_eq!(
        editor.oneshot(request()).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    let mut byte = [0];
    assert_eq!(
        tokio::time::timeout(std::time::Duration::from_secs(3), socket.read(&mut byte))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    http.abort();
    worker.abort();
}

fn mock_worker(
    mut connection: Box<dyn orch_control::ControlConnection>,
    spy: tokio::sync::mpsc::Sender<String>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut sockets = std::collections::BTreeSet::new();
        loop {
            let Some(ServerMessage::Editor(request)) = receive(connection.as_mut()).await.unwrap()
            else {
                continue;
            };
            let operation = match request.operation {
                EditorOperation::Open => EditorOperation::Open,
                EditorOperation::Data { bytes } => {
                    if sockets.contains(&request.stream_id) {
                        connection
                            .send(ClientMessage::Editor(EditorEvent {
                                stream_id: request.stream_id,
                                session_id: request.session_id,
                                operation: EditorOperation::Data { bytes },
                            }))
                            .await
                            .unwrap();
                        continue;
                    }
                    let text = String::from_utf8(bytes).unwrap();
                    if text.contains("\r\n\r\n") {
                        if text.to_ascii_lowercase().contains("upgrade: websocket") {
                            sockets.insert(request.stream_id);
                            EditorOperation::Data {bytes:b"HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n".to_vec()}
                        } else {
                            spy.send(text).await.unwrap();
                            EditorOperation::Data{bytes:b"HTTP/1.1 200 OK\r\nContent-Length: 13\r\nSet-Cookie: unsafe=value\r\n\r\neditor-assets".to_vec()}
                        }
                    } else {
                        continue;
                    }
                }
                _ => EditorOperation::Close,
            };
            connection
                .send(ClientMessage::Editor(EditorEvent {
                    stream_id: request.stream_id,
                    session_id: request.session_id,
                    operation,
                }))
                .await
                .unwrap();
        }
    })
}

async fn launch_editor(
    api: axum::Router,
    session: gatehouse_wire::SessionId,
    token: &str,
) -> url::Url {
    let launch = api
        .clone()
        .oneshot(
            Request::post(format!("/api/v1/sessions/{session}/editor"))
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(launch.status(), StatusCode::OK);
    let value: serde_json::Value =
        serde_json::from_slice(&launch.into_body().collect().await.unwrap().to_bytes()).unwrap();
    url::Url::parse(value["url"].as_str().unwrap()).unwrap()
}

async fn websocket(
    editor: axum::Router,
    path: &str,
) -> (tokio::net::TcpStream, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let routes = editor;
    let http = tokio::spawn(async move {
        axum::serve(listener, routes).await.unwrap();
    });
    let mut socket = tokio::net::TcpStream::connect(address).await.unwrap();
    socket.write_all(format!("GET {path} HTTP/1.1\r\nHost: localhost:8081\r\nOrigin: http://localhost:8081\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n").as_bytes()).await.unwrap();
    let mut handshake = Vec::new();
    while !handshake.ends_with(b"\r\n\r\n") {
        handshake.push(socket.read_u8().await.unwrap());
    }
    assert!(handshake.starts_with(b"HTTP/1.1 101"));
    socket.write_all(b"\x81\x02hi").await.unwrap();
    let mut frame = [0; 4];
    socket.read_exact(&mut frame).await.unwrap();
    assert_eq!(&frame, b"\x81\x02hi");
    (socket, http)
}

async fn grant_editor(fixture: &mut Fixture) {
    for action in [
        SessionAction::Terminal,
        SessionAction::BrowseFiles,
        SessionAction::WriteFiles,
    ] {
        fixture.profile.allowed_actions.insert(action);
    }
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
}
