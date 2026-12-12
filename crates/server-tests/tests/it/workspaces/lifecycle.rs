use super::launch::{fixture, request};
use gatehouse_wire::{CommandId, SessionId};
use mochiba_conversations::{ConversationCommands, ConversationEnding};
use mochiba_gateway::MachineStream;
use mochiba_sessions::{SessionAdmission, SessionPolicy, SessionWorkspace};
use mochiba_state::{Gatehouse, Machine, Principal, ServerError};
use mochiba_workspaces::{WorkspaceBindings, WorkspacePlacementService, WorkspaceService};

async fn acknowledge(server: &Gatehouse, sequence: u64, is_success: bool) {
    let (_, machine): (_, Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();
    server
        .assignment_result(
            &machine.id,
            machine.connection_id.unwrap(),
            sequence,
            is_success,
            None,
        )
        .await
        .unwrap();
}
async fn await_sequence(server: &Gatehouse, sequence: u64) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if server
                .store
                .get("assignments", &format!("workspace-machine-{sequence:020}"))
                .await
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
async fn await_status(server: &Gatehouse, actor: &Principal, id: SessionId, status: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        loop {
            if server.session_ending(actor, id).await.unwrap().status == status {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
#[tokio::test]
async fn retained_children_keep_ready_identity_and_end_requires_every_cleanup_ack() {
    let (_dir, server, actor, profile) = fixture().await;
    let first = request(&actor, &profile);
    let root = first.envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", first)
        .await
        .unwrap();
    acknowledge(&server, 1, true).await;
    let mut child = server
        .session(&actor, &root.to_string())
        .await
        .unwrap()
        .value
        .start;
    child.idempotency_key = CommandId::new();
    child.request.session_id = SessionId::new();
    let child_id = child.request.session_id;
    server
        .save("continuation_parents", &child_id.to_string(), None, &root)
        .await
        .unwrap();
    server
        .save("session_conversations", &child_id.to_string(), None, &root)
        .await
        .unwrap();
    server
        .start_session(&actor, "workspace-machine", child)
        .await
        .unwrap();
    let (_, message): (_, orch_control::ServerMessage) = server
        .document("assignments", "workspace-machine-00000000000000000002")
        .await
        .unwrap();
    let orch_control::ServerMessage::Start {
        workspace: Some(binding),
        ..
    } = message
    else {
        panic!("missing workspace binding")
    };
    assert!(!binding.is_create);
    assert_eq!(binding.conversation_id, root);
    acknowledge(&server, 2, true).await;
    assert_eq!(
        server.end_session(&actor, root).await.unwrap().status,
        "ending"
    );
    await_sequence(&server, 3).await;
    assert!(matches!(
        server.ensure_active_child(root).await,
        Err(ServerError::Conflict)
    ));
    assert!(matches!(
        server
            .start_workspace(&actor, "workspace-test", request(&actor, &profile))
            .await,
        Err(ServerError::Conflict)
    ));
    acknowledge(&server, 3, false).await;
    await_status(&server, &actor, root, "retry_required").await;
    assert!(
        server
            .store
            .get("assignments", "workspace-machine-00000000000000000004")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        server.session_ending(&actor, root).await.unwrap().status,
        "retry_required"
    );
    server.end_session(&actor, root).await.unwrap();
    await_sequence(&server, 4).await;
    acknowledge(&server, 4, true).await;
    await_sequence(&server, 5).await;
    assert!(matches!(
        server
            .start_workspace(&actor, "workspace-test", request(&actor, &profile))
            .await,
        Err(ServerError::Conflict)
    ));
    acknowledge(&server, 5, true).await;
    await_status(&server, &actor, root, "ended").await;
    server
        .start_workspace(&actor, "workspace-test", request(&actor, &profile))
        .await
        .unwrap();
    assert_eq!(
        server
            .session_workspace(&actor, &root.to_string())
            .await
            .unwrap()
            .unwrap()
            .value
            .id,
        "workspace-test"
    );
}
#[tokio::test]
async fn workspace_runtime_grants_rechecked_and_end_obeys_current_terminate_permission() {
    let (_dir, server, actor, profile) = fixture().await;
    let first = request(&actor, &profile);
    let root = first.envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", first)
        .await
        .unwrap();
    let session = server
        .session(&actor, &root.to_string())
        .await
        .unwrap()
        .value;
    let mut workspace = server.workspace(&actor, "workspace-test").await.unwrap();
    workspace.value.enabled = false;
    server
        .put_workspace(&actor, Some(workspace.revision), workspace.value)
        .await
        .unwrap();
    assert!(matches!(
        server
            .ensure_session_workspace_runtime_access(&actor, &session)
            .await,
        Err(ServerError::Forbidden)
    ));
    let mut changed = profile.clone();
    changed
        .allowed_actions
        .remove(&gatehouse_wire::SessionAction::Terminate);
    server.put_profile(&actor, Some(1), changed).await.unwrap();
    assert!(matches!(
        server.end_session(&actor, root).await,
        Err(ServerError::Forbidden)
    ));
    let mut outsider = actor.clone();
    outsider.actor_id = gatehouse_wire::ActorId::new();
    assert!(matches!(
        server.session_workspace(&outsider, &root.to_string()).await,
        Err(ServerError::Forbidden)
    ));
}
#[tokio::test]
async fn interrupted_start_does_not_claim_its_process_was_cleaned_up() {
    let (_dir, server, actor, profile) = fixture().await;
    let launch = request(&actor, &profile);
    let id = launch.envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", launch)
        .await
        .unwrap();
    let (_, message): (_, orch_control::ServerMessage) = server
        .document("assignments", "workspace-machine-00000000000000000001")
        .await
        .unwrap();
    let changes = server
        .acknowledge_workspace_placement(
            &message,
            false,
            Some(orch_control::AssignmentFailure::Interrupted),
        )
        .await
        .unwrap();
    assert!(changes.is_empty(), "not empty: {changes:?}");
    assert!(
        server
            .store
            .get("session_releases", &id.to_string())
            .await
            .unwrap()
            .is_none()
    );
}
