use crate::support::Fixture;
use gatehouse_wire::{ActorId, CommandEnvelope, CommandId, HarnessCommand, TurnId};
use mochiba_accounts::{ApiTokens as _, UserAccounts as _};
use mochiba_session_commands::SessionCommands as _;
use mochiba_session_images::Images as _;
use mochiba_sessions::{SessionAdmission as _, SessionMessages as _};
use mochiba_state::Gatehouse;
use std::time::Duration;

#[tokio::test]
async fn submitted_messages_survive_restart_and_exclude_controls_and_other_owners() {
    tokio::time::timeout(Duration::from_secs(10), journey())
        .await
        .unwrap();
}
async fn journey() {
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("history-test").await;
    let _connection = runner.connect(0).await;
    while fixture.machine(&runner.id).await.connection_id.is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let start = fixture.start();
    let session = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    let attachment = send_messages(&fixture, session).await;
    fixture
        .server
        .command(
            &fixture.admin,
            CommandEnvelope {
                command_id: CommandId::new(),
                session_id: session,
                actor_id: fixture.admin.actor_id,
                command: HarnessCommand::Terminate,
            },
        )
        .await
        .unwrap();
    let restarted = Gatehouse::new(
        fixture.server.store.clone(),
        fixture.server.authority.clone(),
    );
    let first = restarted
        .session_messages(&fixture.admin, session, None)
        .await
        .unwrap();
    assert_eq!(first.items.len(), 4);
    assert_eq!(first.items[0].text, "message 0");
    assert_eq!(first.items[0].delivery_status, "pending");
    assert!(first.items.iter().all(|message| message.images.is_empty()));
    let second = restarted
        .session_messages(&fixture.admin, session, first.next)
        .await
        .unwrap();
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].text, "message 4");
    assert_eq!(second.next, None);
    assert_eq!(second.items[0].images[0].image_id, attachment.image_id);
    let serialized = serde_json::to_string(&second).unwrap();
    assert!(!serialized.contains("data_base64"));
    assert!(!serialized.contains(&attachment.data_base64));
    let other = mochiba_state::Principal {
        actor_id: ActorId::new(),
        ..fixture.admin.clone()
    };
    assert!(
        restarted
            .session_messages(&other, session, None)
            .await
            .is_err()
    );
    ensure_private_routes(&fixture, session, other).await;
}

async fn ensure_private_routes(
    fixture: &Fixture,
    session: gatehouse_wire::SessionId,
    other: mochiba_state::Principal,
) {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt as _;
    fixture
        .server
        .create_user(
            &fixture.admin,
            mochiba_accounts::CreateUser {
                principal: other.clone(),
                username: "other-admin".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 3600;
    let token = fixture
        .server
        .issue_token(
            &fixture.admin,
            mochiba_accounts::IssueToken {
                principal: other,
                expires_at: expires,
            },
        )
        .await
        .unwrap();
    for suffix in ["", "/events", "/usage", "/messages"] {
        let path = format!("/api/v1/sessions/{session}{suffix}");
        for (token, expected) in [
            (&token, StatusCode::FORBIDDEN),
            (&"b".repeat(64), StatusCode::OK),
        ] {
            let response = mochiba_router::router(fixture.server.clone())
                .oneshot(
                    Request::builder()
                        .uri(&path)
                        .header("authorization", format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(response.status(), expected, "{path}");
        }
    }
}

fn test_image() -> gatehouse_wire::ImageAttachment {
    use base64::Engine as _;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgb8(1, 1)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    gatehouse_wire::ImageAttachment {
        image_id: gatehouse_wire::RequestId::new(),
        media_type: "image/png".into(),
        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes.into_inner()),
    }
}

async fn send_messages(
    fixture: &Fixture,
    session: gatehouse_wire::SessionId,
) -> gatehouse_wire::ImageAttachment {
    let attachment = test_image();
    fixture
        .server
        .upload_image(&fixture.admin, session, attachment.clone())
        .await
        .unwrap();
    for index in 0..5 {
        let command = CommandEnvelope {
            command_id: CommandId::new(),
            session_id: session,
            actor_id: fixture.admin.actor_id,
            command: if index == 4 {
                HarnessCommand::SendRichMessage {
                    turn_id: TurnId::new(),
                    text: format!("message {index}"),
                    images: vec![attachment.clone()],
                }
            } else {
                HarnessCommand::SendMessage {
                    turn_id: TurnId::new(),
                    text: format!("message {index}"),
                }
            },
        };
        fixture
            .server
            .command(&fixture.admin, command.clone())
            .await
            .unwrap();
        fixture
            .server
            .command(&fixture.admin, command.clone())
            .await
            .unwrap();
        let altered = CommandEnvelope {
            command: HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: "conflict".into(),
            },
            ..command
        };
        assert!(
            fixture
                .server
                .command(&fixture.admin, altered)
                .await
                .is_err()
        );
    }
    attachment
}

#[tokio::test]
async fn failed_start_and_queued_message_expose_safe_reasons() {
    use orch_control::{AssignmentFailure, ClientMessage, ServerMessage};
    tokio::time::timeout(Duration::from_secs(10), async {
        let fixture = Fixture::new().await;
        let runner = fixture.enroll("failure-test").await;
        let mut connection = runner.connect(0).await;
        while fixture.machine(&runner.id).await.connection_id.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let start = fixture.start();
        let session = start.request.session_id;
        fixture.server.start_session(&fixture.admin, &runner.id, start).await.unwrap();
        fixture.server.command(&fixture.admin, CommandEnvelope {
            command_id: CommandId::new(), session_id: session, actor_id: fixture.admin.actor_id,
            command: HarnessCommand::SendMessage { turn_id: TurnId::new(), text: "Test".into() },
        }).await.unwrap();
        for (expected, reason) in [(1, AssignmentFailure::HarnessProtocol), (2, AssignmentFailure::SessionUnavailable)] {
            let assignment = crate::support::receive(connection.as_mut()).await.unwrap().unwrap();
            assert!(matches!(assignment, ServerMessage::Start { sequence, .. } | ServerMessage::Command { sequence, .. } if sequence == expected));
            connection.send(ClientMessage::AssignmentResult { sequence: expected, is_success: false, failure: Some(reason) }).await.unwrap();
        }
        loop {
            let page = fixture.server.session_messages(&fixture.admin, session, None).await.unwrap();
            if page.items[0].delivery_status == "rejected" {
                assert_eq!(page.items[0].rejection_reason.as_deref(), Some(AssignmentFailure::SessionUnavailable.message()));
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let record = fixture.server.session(&fixture.admin, &session.to_string()).await.unwrap();
        assert_eq!(record.value.status, "failed");
        assert_eq!(record.value.failure_reason.as_deref(), Some(AssignmentFailure::HarnessProtocol.message()));
    }).await.unwrap();
}
