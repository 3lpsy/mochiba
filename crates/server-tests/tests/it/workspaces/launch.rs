use super::definition;
use gatehouse_wire::*;
use mochiba_sessions::{SessionAdmission, SessionPolicy, SessionWorkspace};
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError};
use mochiba_workspaces::StartWorkspaceRequest;
use mochiba_workspaces::{WorkspaceAdmissionService, WorkspacePlacementService, WorkspaceService};

pub(crate) async fn fixture() -> (tempfile::TempDir, Gatehouse, Principal, Profile) {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&actor, None, profile.clone())
        .await
        .unwrap();
    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: std::collections::BTreeMap::new(),
        id: "workspace-machine".into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "test".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: Some(RequestId::new()),
        connection_id: Some(RequestId::new()),
        capacity: 8,
        capabilities: std::collections::BTreeSet::default(),
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", &machine.id, None, &machine)
        .await
        .unwrap();
    server
        .put_workspace(&actor, None, definition(actor.actor_id, profile.id))
        .await
        .unwrap();
    (directory, server, actor, profile)
}
pub(crate) fn request(actor: &Principal, profile: &Profile) -> StartWorkspaceRequest {
    StartWorkspaceRequest {
        expected_revision: 1,
        account_id: None,
        credentials: vec![],
        envelope: StartSessionEnvelope {
            actor_id: actor.actor_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: SessionId::new(),
                owner_id: actor.actor_id,
                profile_id: profile.id,
                harness: HarnessKind::Claude,
                workspace: "/workspace".into(),
                execution: profile.execution.clone(),
                assets: profile.assets.clone(),
                allowed_actions: profile.allowed_actions.clone(),
                options: HarnessOptions {
                    approval_policy: ApprovalPolicy::Untrusted,
                    allowed_approval_policies: profile.approval_policies.clone(),
                    ..HarnessOptions::default()
                },
            },
        },
    }
}
#[tokio::test]
async fn launch_pins_machine_resolves_path_and_retries_without_another_writer() {
    let (_dir, server, actor, profile) = fixture().await;
    let launch = request(&actor, &profile);
    let envelope = launch.envelope.clone();
    let id = envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", launch)
        .await
        .unwrap();
    let session = server.session(&actor, &id.to_string()).await.unwrap().value;
    assert_eq!(session.machine_id, "workspace-machine");
    assert_eq!(
        session.start.request.workspace,
        "/workspace/.gatehouse-workspaces/workspace-test"
    );
    assert_eq!(
        server
            .session_workspace(&actor, &id.to_string())
            .await
            .unwrap()
            .unwrap()
            .value
            .id,
        "workspace-test"
    );
    let mut retry = request_for(envelope);
    retry.expected_revision = 1;
    server
        .start_workspace(&actor, "workspace-test", retry)
        .await
        .unwrap();
    assert_eq!(
        server.store.list("assignments", 100).await.unwrap().len(),
        1
    );
    assert!(matches!(
        server
            .start_workspace(&actor, "workspace-test", request_for(session.start.clone()))
            .await,
        Ok(())
    ));
    let another = request(&actor, &profile);
    assert!(matches!(
        server
            .start_workspace(&actor, "workspace-test", another)
            .await,
        Err(ServerError::Conflict)
    ));
}
fn request_for(envelope: StartSessionEnvelope) -> StartWorkspaceRequest {
    StartWorkspaceRequest {
        expected_revision: 1,
        envelope,
        account_id: None,
        credentials: vec![],
    }
}
#[tokio::test]
async fn terminal_status_without_cleanup_ack_does_not_release_workspace() {
    let (_dir, server, actor, profile) = fixture().await;
    let first = request(&actor, &profile);
    let id = first.envelope.request.session_id;
    server
        .start_workspace(&actor, "workspace-test", first)
        .await
        .unwrap();
    let record = server.session(&actor, &id.to_string()).await.unwrap();
    let mut value = record.value;
    value.status = "completed".into();
    server
        .save("sessions", &id.to_string(), Some(record.revision), &value)
        .await
        .unwrap();
    assert!(matches!(
        server
            .start_workspace(&actor, "workspace-test", request(&actor, &profile))
            .await,
        Err(ServerError::Conflict)
    ));
    let message = orch_control::ServerMessage::Command {
        traceparent: None,
        sequence: 2,
        expires_at_unix_seconds: mochiba_state::now() + 60,
        envelope: CommandEnvelope {
            actor_id: actor.actor_id,
            session_id: id,
            command_id: CommandId::new(),
            command: HarnessCommand::Terminate,
        },
    };
    server
        .store
        .apply(
            server
                .acknowledge_workspace_placement(&message, true, None)
                .await
                .unwrap(),
        )
        .await
        .unwrap();
    server
        .start_workspace(&actor, "workspace-test", request(&actor, &profile))
        .await
        .unwrap();
}
#[tokio::test]
async fn raw_managed_paths_and_stale_revision_fail_before_any_assignment() {
    let (_dir, server, actor, profile) = fixture().await;
    let mut launch = request(&actor, &profile);
    launch.expected_revision = 99;
    assert!(matches!(
        server
            .start_workspace(&actor, "workspace-test", launch)
            .await,
        Err(ServerError::Conflict)
    ));
    let mut raw = request(&actor, &profile).envelope;
    raw.request.workspace = "/workspace/.gatehouse-workspaces/workspace-test".into();
    assert!(matches!(
        server.start_session(&actor, "workspace-machine", raw).await,
        Err(ServerError::Forbidden)
    ));
    let assignments = server.store.list("assignments", 100).await.unwrap();
    assert!(assignments.is_empty(), "not empty: {assignments:?}");
}

#[tokio::test]
async fn failed_credential_preparation_releases_only_an_undispatched_start() {
    let (_dir, server, actor, profile) = fixture().await;
    let launch = request(&actor, &profile);
    let id = launch.envelope.request.session_id;
    let credential = gatehouse_vault::LeaseRequest {
        credential_id: "missing-vault".into(),
        session_id: id,
        environment_name: "TEST_KEY".into(),
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "harness".into(),
        ttl_seconds: 60,
    };
    assert!(
        server
            .start_configured(
                &actor,
                "",
                launch.envelope,
                vec![credential],
                None,
                Some(mochiba_workspaces::WorkspaceStart {
                    id: "workspace-test".into(),
                    revision: 1
                })
            )
            .await
            .is_err()
    );
    let assignments = server.store.list("assignments", 100).await.unwrap();
    assert!(assignments.is_empty(), "not empty: {assignments:?}");
    assert!(
        server
            .store
            .get("session_releases", &id.to_string())
            .await
            .unwrap()
            .is_some()
    );
    server
        .start_workspace(&actor, "workspace-test", request(&actor, &profile))
        .await
        .unwrap();
}

#[tokio::test]
async fn explicit_worker_is_respected_for_new_and_placed_workspaces() {
    let (_dir, server, actor, profile) = fixture().await;
    let (_, mut other): (_, Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();
    other.id = "z-alternative".into();
    server
        .save("machines", &other.id, None, &other)
        .await
        .unwrap();
    let workspace = mochiba_workspaces::WorkspaceStart {
        id: "workspace-test".into(),
        revision: 1,
    };
    let launch = request(&actor, &profile).envelope;
    let session = launch.request.session_id;
    server
        .start_configured(
            &actor,
            &other.id,
            launch,
            vec![],
            None,
            Some(workspace.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        server
            .session(&actor, &session.to_string())
            .await
            .unwrap()
            .value
            .machine_id,
        other.id
    );
    let mut another = request(&actor, &profile).envelope;
    assert!(matches!(
        server
            .prepare_workspace_admission(
                &actor,
                &profile,
                &mut another,
                "workspace-machine",
                Some(&workspace)
            )
            .await,
        Err(ServerError::Conflict)
    ));
}
