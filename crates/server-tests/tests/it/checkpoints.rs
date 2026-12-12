use crate::workspaces::launch;
use axum::{
    body::Body,
    http::{HeaderValue, Request, StatusCode, header},
};
use gatehouse_wire::{
    CommandEnvelope, CommandId, EventEnvelope, GitFileStat, GitResult, HarnessCommand,
    HarnessEvent, SessionAction, TurnId,
};
use http_body_util::BodyExt as _;
use mochiba_accounts::ApiTokens as _;
use mochiba_checkpoint::{CheckpointFile, PackedWorkspace};
use mochiba_conversations::{ConversationCheckpointsHistory, ConversationCheckpointsLegacy};
use mochiba_gateway::MachineStream;
use mochiba_session_commands::SessionCommands;
use mochiba_session_events::SessionIngest as _;
use mochiba_sessions::{SessionPolicy as _, SessionWorkspace as _};
use mochiba_state::Machine;
use std::collections::BTreeMap;
use tower::ServiceExt as _;

#[tokio::test]
async fn a_checkpoint_keeps_steering_submitted_before_its_completion() {
    let (_dir, server, actor, start, connection) = crate::conversation::workflow_fixture().await;
    let session = start.request.session_id;
    let turn = TurnId::new();
    let command = |command| CommandEnvelope {
        actor_id: actor.actor_id,
        command_id: CommandId::new(),
        session_id: session,
        command,
    };
    server
        .command(
            &actor,
            command(HarnessCommand::SendMessage {
                turn_id: turn,
                text: "Prepare a draft".into(),
            }),
        )
        .await
        .unwrap();
    let steer = |text: &str| {
        command(HarnessCommand::SteerMessage {
            turn_id: turn,
            text: text.to_owned(),
        })
    };
    server
        .command(&actor, steer("Include the totals"))
        .await
        .unwrap();
    for sequence in 1..=3 {
        server
            .assignment_result("switch-machine", connection, sequence, true, None)
            .await
            .unwrap();
    }
    crate::conversation::workflow_event(
        &server,
        connection,
        session,
        HarnessEvent::TextDelta {
            turn_id: turn,
            text: "Totals are ready".into(),
        },
    )
    .await;
    crate::conversation::workflow_event(
        &server,
        connection,
        session,
        HarnessEvent::TurnCompleted {
            turn_id: turn,
            is_success: true,
            summary: None,
        },
    )
    .await;
    server
        .command(&actor, steer("Submitted after completion"))
        .await
        .unwrap();
    let point = server.checkpoint_at(&actor, session, 2).await.unwrap();
    let history = server.checkpoint_history(&actor, point).await.unwrap();
    assert_eq!(history.len(), 3);
    assert!(history[0].text.starts_with("Prepare a draft"));
    assert!(history[1].text.starts_with("Include the totals"));
    assert_eq!(history[2].text, "Totals are ready");
}

async fn get_changes(app: &axum::Router, token: &str, uri: &str) -> (StatusCode, bytes::Bytes) {
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(uri)
                .header(
                    header::AUTHORIZATION,
                    HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
                )
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = response.into_body().collect().await.unwrap().to_bytes();
    (status, body)
}

fn pack_checkpoint(files: &[(&str, &[u8])]) -> PackedWorkspace {
    let map = files
        .iter()
        .map(|(path, bytes)| {
            (
                (*path).to_owned(),
                CheckpointFile::new(bytes, false).unwrap(),
            )
        })
        .collect::<BTreeMap<_, _>>();
    PackedWorkspace::pack(&map).unwrap()
}

async fn ingest_turn(
    server: &mochiba_state::Gatehouse,
    machine: &Machine,
    session: gatehouse_wire::SessionId,
    sequence: u64,
    files: &[(&str, &[u8])],
) {
    let archive = pack_checkpoint(files);
    let envelope = EventEnvelope {
        session_id: session,
        sequence,
        emitted_at_unix_ms: sequence * 100,
        event: HarnessEvent::TurnCompleted {
            turn_id: TurnId::new(),
            is_success: true,
            summary: None,
        },
    };
    server
        .ingest_checkpoint(
            &machine.id,
            machine.connection_id.unwrap(),
            sequence,
            envelope,
            Some(archive),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn checkpoint_changes_endpoint_returns_line_stats_and_enforces_browse_files() {
    let (_dir, server, actor, mut profile) = launch::fixture().await;
    profile
        .allowed_actions
        .extend([SessionAction::Observe, SessionAction::BrowseFiles]);
    server
        .put_profile(&actor, Some(1), profile.clone())
        .await
        .unwrap();
    let start = launch::request(&actor, &profile);
    let session = start.envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", start)
        .await
        .unwrap();
    let (_, machine): (_, Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();

    ingest_turn(
        &server,
        &machine,
        session,
        1,
        &[
            ("main.rs", b"fn main() {\n    println!(\"old\");\n}\n"),
            ("removed.txt", b"obsolete\nline\n"),
        ],
    )
    .await;
    ingest_turn(
        &server,
        &machine,
        session,
        2,
        &[
            (
                "main.rs",
                b"fn main() {\n    println!(\"new\");\n    println!(\"more\");\n}\n",
            ),
            ("logo.bin", b"\x89PNG\0\x01\x02"),
        ],
    )
    .await;

    let token = server
        .issue_token(
            &actor,
            mochiba_accounts::IssueToken {
                principal: actor.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    let app = mochiba_router::router(server.clone());
    let base_uri = format!("/api/v1/sessions/{session}/checkpoints/2/changes");

    let (status, body) = get_changes(&app, &token, &base_uri).await;
    assert_eq!(status, StatusCode::OK);
    let result: GitResult = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        result,
        GitResult::Files {
            paths: vec!["logo.bin".into(), "main.rs".into(), "removed.txt".into()],
            is_truncated: false,
            stats: vec![
                GitFileStat {
                    path: "logo.bin".into(),
                    added: 0,
                    removed: 0,
                    is_binary: true,
                },
                GitFileStat {
                    path: "main.rs".into(),
                    added: 2,
                    removed: 1,
                    is_binary: false,
                },
                GitFileStat {
                    path: "removed.txt".into(),
                    added: 0,
                    removed: 2,
                    is_binary: false,
                },
            ],
        }
    );

    let (status, patch_body) = get_changes(&app, &token, &format!("{base_uri}?path=main.rs")).await;
    assert_eq!(status, StatusCode::OK);
    let GitResult::Patch {
        patch,
        is_truncated,
    } = serde_json::from_slice(&patch_body).unwrap()
    else {
        panic!("expected Patch");
    };
    assert!(!is_truncated);
    assert!(patch.contains("+    println!(\"new\");"));

    // Revoking BrowseFiles from the profile forbids checkpoint change access.
    profile.allowed_actions.remove(&SessionAction::BrowseFiles);
    server.put_profile(&actor, Some(2), profile).await.unwrap();
    let (status, _) = get_changes(&app, &token, &base_uri).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}
