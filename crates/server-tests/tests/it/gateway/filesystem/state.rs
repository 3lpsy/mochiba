use crate::support::{Fixture, event, expect_ack, receive, report_success};
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{
    FilesystemOperation, FilesystemRequest, HarnessEvent, HarnessKind, RequestId, SessionAction,
    TurnId,
};
use mochiba_filesystem::FilesystemRequests as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use orch_control::{ClientMessage, ServerMessage};
use tower::ServiceExt;

async fn post_filesystem(fixture: &Fixture, request: &FilesystemRequest) -> StatusCode {
    mochiba_router::router(fixture.server.clone())
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!(
                    "/api/v1/sessions/{}/filesystem",
                    request.session_id
                ))
                .header("authorization", format!("Bearer {}", "b".repeat(64)))
                .header("content-type", "application/json")
                .body(Body::from(serde_json::to_vec(request).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn failed_session_allows_read_only_browse_while_connected_and_rejects_mutations_or_disconnect()
 {
    let mut fixture = Fixture::new().await;
    fixture.profile.harnesses.insert(HarnessKind::OpenCode);
    fixture.profile.allowed_actions.extend([
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
        SessionAction::DeleteFiles,
    ]);
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
    let runner = fixture.enroll("opencode-files").await;
    let mut connection = runner.connect(0).await;
    let mut start = fixture.start();
    start.request.harness = HarnessKind::OpenCode;
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    receive(connection.as_mut()).await.unwrap();
    report_success(connection.as_mut(), 1).await;
    let mut envelope = event(id, 1);
    envelope.event = HarnessEvent::TurnCompleted {
        turn_id: TurnId::new(),
        is_success: true,
        summary: None,
    };
    connection
        .send(ClientMessage::Event {
            sequence: 1,
            envelope,
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 1).await;
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: id,
        root_id: "workspace".into(),
        path: String::new(),
        operation: FilesystemOperation::Capabilities,
    };
    fixture
        .server
        .request_filesystem(&fixture.admin, request.clone())
        .await
        .unwrap();
    assert!(matches!(
        receive(connection.as_mut()).await.unwrap(),
        Some(ServerMessage::Filesystem { .. })
    ));
    let mut envelope = event(id, 2);
    envelope.event = HarnessEvent::Status {
        status: gatehouse_wire::SessionStatus::Failed,
    };
    connection
        .send(ClientMessage::Event {
            sequence: 2,
            envelope,
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 2).await;

    // Connected orchestrator still serves read-only browse on a failed session.
    let read_only = FilesystemRequest {
        request_id: RequestId::new(),
        ..request.clone()
    };
    assert_eq!(post_filesystem(&fixture, &read_only).await, StatusCode::OK);
    assert!(matches!(
        receive(connection.as_mut()).await.unwrap(),
        Some(ServerMessage::Filesystem { .. })
    ));

    // All mutations on a stopped/failed session return HTTP 410 Gone.
    for mutation in [
        FilesystemRequest {
            request_id: RequestId::new(),
            path: "a.txt".into(),
            operation: FilesystemOperation::Create { bytes: vec![1] },
            ..request.clone()
        },
        FilesystemRequest {
            request_id: RequestId::new(),
            path: "dir".into(),
            operation: FilesystemOperation::Mkdir,
            ..request.clone()
        },
        FilesystemRequest {
            request_id: RequestId::new(),
            path: "a.txt".into(),
            operation: FilesystemOperation::Write {
                bytes: vec![1],
                expected_version: "v1".into(),
            },
            ..request.clone()
        },
        FilesystemRequest {
            request_id: RequestId::new(),
            path: "a.txt".into(),
            operation: FilesystemOperation::Rename {
                destination: "b.txt".into(),
                expected_version: "v1".into(),
            },
            ..request.clone()
        },
        FilesystemRequest {
            request_id: RequestId::new(),
            path: "a.txt".into(),
            operation: FilesystemOperation::Delete {
                expected_version: "v1".into(),
            },
            ..request.clone()
        },
    ] {
        assert_eq!(post_filesystem(&fixture, &mutation).await, StatusCode::GONE);
    }

    // Once the orchestrator disconnects, read-only browse returns HTTP 410 Gone.
    drop(connection);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let probe = FilesystemRequest {
                request_id: RequestId::new(),
                ..request.clone()
            };
            if post_filesystem(&fixture, &probe).await == StatusCode::GONE {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
