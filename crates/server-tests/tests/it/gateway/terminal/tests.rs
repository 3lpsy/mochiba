use super::filesystem::launch;
use crate::support::Fixture;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{ActorId, RequestId, SessionAction, TerminalOperation, TerminalRequest};
use http_body_util::BodyExt;
use mochiba_enrollment::EnrollmentService as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use mochiba_terminal::TerminalService as _;
use std::time::Duration;
use tower::ServiceExt;
async fn read_until(
    fixture: &Fixture,
    session: gatehouse_wire::SessionId,
    terminal: RequestId,
    needle: &str,
    after: &mut u64,
) -> String {
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut bytes = Vec::new();
        loop {
            let page = fixture
                .server
                .terminal_output(&fixture.admin, &session.to_string(), terminal, *after)
                .await
                .unwrap();
            *after = page.next;
            for chunk in page.chunks {
                bytes.extend(chunk.bytes);
            }
            let text = String::from_utf8_lossy(&bytes);
            if text.contains(needle) {
                return text.into_owned();
            }
            assert!(!page.is_closed, "terminal closed: {text}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn browser_terminal_runs_on_orchestrator_and_closes_on_control_disconnect() {
    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut fixture = Fixture::new().await;
    fixture
        .profile
        .allowed_actions
        .insert(SessionAction::Terminal);
    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
    let runner = fixture.enroll("terminal").await;
    let (mut control, manager) =
        launch(&fixture, &runner.id, runner.connector(), root.path()).await;
    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    let session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.machine(&runner.id).await.acknowledged_assignment < 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let terminal = RequestId::new();
    let open = TerminalRequest {
        request_id: terminal,
        terminal_id: terminal,
        actor_id: fixture.admin.actor_id,
        session_id: session,
        operation: TerminalOperation::Open {
            columns: 80,
            rows: 24,
        },
    };
    open_http(&fixture, session, terminal).await;
    let input=TerminalRequest{request_id:RequestId::new(),operation:TerminalOperation::Input{bytes:b"stty -echo; printf one >> terminal-count; printf '\\120\\124\\131\\137\\117\\113\\n'\n".to_vec()},..open.clone()};
    fixture
        .server
        .terminal_command(&fixture.admin, input.clone())
        .await
        .unwrap();
    fixture
        .server
        .terminal_command(&fixture.admin, input)
        .await
        .unwrap();
    let mut after = 0;
    read_until(&fixture, session, terminal, "PTY_OK", &mut after).await;
    assert_eq!(
        std::fs::read_to_string(workspace.join("terminal-count")).unwrap(),
        "one"
    );
    resize_and_report(&fixture, &open).await;
    assert!(
        read_until(&fixture, session, terminal, "30 100", &mut after)
            .await
            .contains("30 100")
    );
    ensure_output_restart(&fixture, &open, after).await;
    ensure_terminal_capacity_and_close(&fixture, &manager, &open).await;
    ensure_owner_denied(&fixture, &manager, open).await;
    assert!(!control.task.as_ref().unwrap().is_finished());
    fixture
        .server
        .revoke_machine(&fixture.admin, &runner.id)
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), control.task.take().unwrap())
        .await
        .unwrap()
        .unwrap();
    // Revocation may end the stream cleanly or be seen as refused or dropped, depending on timing.
    assert!(
        matches!(
            result,
            Ok(())
                | Err(orch_control::ControlError::Invalid
                    | orch_control::ControlError::Unauthorized
                    | orch_control::ControlError::Unavailable)
        ),
        "{result:?}"
    );
    assert_eq!(manager.session_count().await, 0);
}

async fn open_http(fixture: &Fixture, session: gatehouse_wire::SessionId, terminal: RequestId) {
    let app = mochiba_router::router(fixture.server.clone());
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/v1/sessions/{session}/terminals"))
                .header("authorization", format!("Bearer {}", "b".repeat(64)))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"terminal_id":terminal,"columns":80,"rows":24}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["accepted"],
        true
    );
}

async fn ensure_owner_denied(
    fixture: &Fixture,
    manager: &orch_core::SessionManager,
    open: TerminalRequest,
) {
    let session = open.session_id;
    let terminal = open.terminal_id;
    let attacker = mochiba_state::Principal {
        actor_id: ActorId::new(),
        is_admin: true,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    assert!(
        fixture
            .server
            .terminal_output(&attacker, &session.to_string(), terminal, 0)
            .await
            .is_err()
    );
    assert!(
        manager
            .terminal(TerminalRequest {
                actor_id: attacker.actor_id,
                ..open
            })
            .await
            .is_err()
    );
}

async fn resize_and_report(fixture: &Fixture, open: &TerminalRequest) {
    fixture
        .server
        .terminal_command(
            &fixture.admin,
            TerminalRequest {
                request_id: RequestId::new(),
                operation: TerminalOperation::Resize {
                    columns: 100,
                    rows: 30,
                },
                ..open.clone()
            },
        )
        .await
        .unwrap();
    fixture
        .server
        .terminal_command(
            &fixture.admin,
            TerminalRequest {
                request_id: RequestId::new(),
                operation: TerminalOperation::Input {
                    bytes: b"stty size\n".to_vec(),
                },
                ..open.clone()
            },
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn late_close_acknowledgement_is_scoped_to_the_authenticated_machine_session() {
    use crate::support::{event, expect_ack, receive, report_success};
    use gatehouse_wire::{TerminalEnvelope, TerminalEvent};
    use orch_control::ClientMessage;
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("late-close").await;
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
    let terminal_id = RequestId::new();
    connection
        .send(ClientMessage::Terminal(TerminalEnvelope {
            session_id: session,
            terminal_id,
            event: TerminalEvent::Closed,
        }))
        .await
        .unwrap();
    connection
        .send(ClientMessage::Event {
            sequence: 1,
            envelope: event(session, 1),
        })
        .await
        .unwrap();
    expect_ack(connection.as_mut(), 1).await;
    let other = fixture.enroll("other-late-close").await;
    let _other_connection = other.connect(0).await;
    let start = fixture.start();
    let other_session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &other.id, start)
        .await
        .unwrap();
    connection
        .send(ClientMessage::Terminal(TerminalEnvelope {
            session_id: other_session,
            terminal_id,
            event: TerminalEvent::Closed,
        }))
        .await
        .unwrap();
    assert!(receive(connection.as_mut()).await.is_err());
}

async fn ensure_terminal_capacity_and_close(
    fixture: &Fixture,
    manager: &orch_core::SessionManager,
    original: &TerminalRequest,
) {
    let mut opened = Vec::new();
    for _ in 1..gatehouse_wire::TERMINALS_PER_SESSION {
        let terminal = RequestId::new();
        let request = TerminalRequest {
            request_id: terminal,
            terminal_id: terminal,
            ..original.clone()
        };
        fixture
            .server
            .terminal_command(&fixture.admin, request.clone())
            .await
            .unwrap();
        opened.push(request);
    }
    let extra = TerminalRequest {
        request_id: RequestId::new(),
        terminal_id: RequestId::new(),
        ..original.clone()
    };
    assert!(matches!(
        fixture
            .server
            .terminal_command(&fixture.admin, extra.clone())
            .await,
        Err(mochiba_state::ServerError::Conflict)
    ));
    assert!(matches!(
        manager.terminal(extra).await,
        Err(orch_core::CoreError::CapacityExhausted)
    ));
    for (index, open) in opened.into_iter().enumerate() {
        let close = TerminalRequest {
            request_id: RequestId::new(),
            operation: TerminalOperation::Close,
            ..open.clone()
        };
        fixture
            .server
            .terminal_command(&fixture.admin, close.clone())
            .await
            .unwrap();
        fixture
            .server
            .terminal_command(&fixture.admin, close)
            .await
            .unwrap();
        if index == 0 {
            let resize = TerminalRequest {
                request_id: RequestId::new(),
                operation: TerminalOperation::Resize {
                    columns: 90,
                    rows: 23,
                },
                ..open.clone()
            };
            fixture
                .server
                .terminal_command(&fixture.admin, resize)
                .await
                .unwrap();
            let input = TerminalRequest {
                request_id: RequestId::new(),
                operation: TerminalOperation::Input { bytes: vec![13] },
                ..open.clone()
            };
            assert!(matches!(
                fixture.server.terminal_command(&fixture.admin, input).await,
                Err(mochiba_state::ServerError::Conflict)
            ));
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let page = fixture
                        .server
                        .terminal_output(
                            &fixture.admin,
                            &open.session_id.to_string(),
                            open.terminal_id,
                            0,
                        )
                        .await
                        .unwrap();
                    assert!(!page.is_running);
                    if page.is_closed {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
        }
    }
    ensure_closed_terminals_leave_room(fixture, original).await;
}

async fn ensure_closed_terminals_leave_room(fixture: &Fixture, original: &TerminalRequest) {
    let app = mochiba_router::router(fixture.server.clone());
    let response = app
        .oneshot(
            Request::builder()
                .uri(format!(
                    "/api/v1/sessions/{}/terminals",
                    original.session_id
                ))
                .header("authorization", format!("Bearer {}", "b".repeat(64)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
        serde_json::from_slice::<Vec<RequestId>>(&body).unwrap(),
        [original.terminal_id]
    );
    let replacement = RequestId::new();
    let open = TerminalRequest {
        request_id: replacement,
        terminal_id: replacement,
        ..original.clone()
    };
    fixture
        .server
        .terminal_command(&fixture.admin, open.clone())
        .await
        .unwrap();
    fixture
        .server
        .terminal_command(
            &fixture.admin,
            TerminalRequest {
                request_id: RequestId::new(),
                operation: TerminalOperation::Close,
                ..open
            },
        )
        .await
        .unwrap();
}

async fn ensure_output_restart(fixture: &Fixture, open: &TerminalRequest, mut after: u64) {
    let session = open.session_id.to_string();
    // The shell may still print its prompt after the awaited text, so wait for quiet output.
    tokio::time::timeout(Duration::from_secs(5), async {
        let mut quiet = 0;
        while quiet < 3 {
            let page = fixture
                .server
                .terminal_output(&fixture.admin, &session, open.terminal_id, after)
                .await
                .unwrap();
            quiet = if page.chunks.is_empty() { quiet + 1 } else { 0 };
            after = page.next;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .unwrap();
    let page = fixture
        .server
        .terminal_output(&fixture.admin, &session, open.terminal_id, after)
        .await
        .unwrap();
    assert!(page.chunks.is_empty());
    let page = fixture
        .server
        .terminal_output(&fixture.admin, &session, open.terminal_id, 0)
        .await
        .unwrap();
    assert_eq!(page.next, after);
    fixture
        .server
        .terminal_command(
            &fixture.admin,
            TerminalRequest {
                request_id: RequestId::new(),
                operation: TerminalOperation::Input {
                    bytes: b"printf 'REFRESH_%s\\n' tail\n".to_vec(),
                },
                ..open.clone()
            },
        )
        .await
        .unwrap();
    let mut restart = 0;
    read_until(
        fixture,
        open.session_id,
        open.terminal_id,
        "REFRESH_tail",
        &mut restart,
    )
    .await;
    assert!(restart > after);
    let replay = fixture
        .server
        .terminal_output(&fixture.admin, &session, open.terminal_id, after - 1)
        .await
        .unwrap();
    assert!(replay.next >= restart);
    assert!(replay.chunks.iter().any(|chunk| chunk.sequence == after));
}
