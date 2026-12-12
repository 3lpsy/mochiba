use super::launch::{fixture, request};
use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionStatus, WorkspacePrepared};
use gatehouse_workspace::{AcquisitionRoute, WorkspaceSource};
use mochiba_session_events::SessionIngest;
use mochiba_sessions::{SessionPolicy, SessionWorkspace};
use mochiba_source_control::GitAccess;
use mochiba_state::{Machine, ServerError};
use mochiba_workspaces::{
    WorkspaceBindings, WorkspaceGit, WorkspacePlacementService, WorkspaceService,
};

#[tokio::test]
async fn git_origin_advertisement_and_prepared_event_pin_commit_before_ready() {
    let (_dir, server, actor, profile) = fixture().await;
    save_git_workspace(&server, &actor, &profile).await;
    assert!(matches!(
        server
            .start_workspace(&actor, "git-project", request(&actor, &profile))
            .await,
        Err(ServerError::Unavailable)
    ));
    let machine = advertise_git(&server).await;
    let launch = request(&actor, &profile);
    let session = launch.envelope.request.session_id;
    let retry_envelope = launch.envelope.clone();
    server
        .start_workspace(&actor, "git-project", launch)
        .await
        .unwrap();
    let binding = server
        .workspace_session_binding(session)
        .await
        .unwrap()
        .unwrap();
    assert!(binding.git.is_some());
    let ready = EventEnvelope {
        session_id: session,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::Status {
            status: SessionStatus::Ready,
        },
    };
    assert!(matches!(
        server
            .ingest(
                &machine.id,
                machine.connection_id.unwrap(),
                1,
                ready.clone()
            )
            .await,
        Err(ServerError::Conflict)
    ));
    let mut prepared = WorkspacePrepared {
        workspace_id: binding.workspace_id.clone(),
        placement_id: binding.placement_id.clone(),
        generation: binding.generation + 1,
        commit: "a".repeat(40),
    };
    let event = |value: WorkspacePrepared| EventEnvelope {
        session_id: session,
        sequence: 1,
        emitted_at_unix_ms: 1,
        event: HarnessEvent::WorkspacePrepared { workspace: value },
    };
    assert!(matches!(
        server
            .ingest(
                &machine.id,
                machine.connection_id.unwrap(),
                1,
                event(prepared.clone())
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    prepared.generation = binding.generation;
    server
        .ingest(
            &machine.id,
            machine.connection_id.unwrap(),
            1,
            event(prepared),
        )
        .await
        .unwrap();
    let mut ready = ready;
    ready.sequence = 2;
    server
        .ingest(&machine.id, machine.connection_id.unwrap(), 2, ready)
        .await
        .unwrap();
    let mut retry = request(&actor, &profile);
    retry.envelope = retry_envelope;
    server
        .start_workspace(&actor, "git-project", retry)
        .await
        .unwrap();
    assert_eq!(
        server.workspace_session_binding(session).await.unwrap(),
        Some(binding)
    );
    assert_eq!(
        server
            .prepared_workspace_placement(&actor, "git-project")
            .await
            .unwrap()
            .unwrap()
            .checked_out_commit,
        Some("a".repeat(40))
    );
}

#[tokio::test]
async fn artifact_prepared_commit_cannot_override_the_verified_manifest() {
    use gatehouse_wire::{
        RequestId, WorkspaceGitArtifact, WorkspaceGitManifest, WorkspaceGitSource,
    };
    let (_dir, server, actor, profile) = fixture().await;
    let workspace = super::definition(actor.actor_id, profile.id);
    let id = workspace.id.clone();
    let launch = request(&actor, &profile);
    let session_id = launch.envelope.request.session_id;
    server.start_workspace(&actor, &id, launch).await.unwrap();
    let mut binding = server
        .workspace_session_binding(session_id)
        .await
        .unwrap()
        .unwrap();
    let (_, session): (_, mochiba_state::SessionRecord) = server
        .document("sessions", &session_id.to_string())
        .await
        .unwrap();
    binding.git = Some(Box::new(WorkspaceGitSource {
        worktree: None,
        credential: None,
        repository: "https://git.example.invalid/project.git".into(),
        reference: "main".into(),
        expected_commit: None,
        ssh_known_hosts: None,
        ca_pem: None,
        artifact: Some(WorkspaceGitArtifact {
            artifact_id: RequestId::new(),
            manifest: WorkspaceGitManifest {
                repository: "https://git.example.invalid/project.git".into(),
                commit: "a".repeat(40),
                sha256: "b".repeat(64),
                bundle_bytes: 10,
                file_count: 1,
                checkout_bytes: 10,
            },
            workspace_id: binding.workspace_id.clone(),
            workspace_revision: 1,
            profile_id: binding.profile_id,
            actor_id: binding.actor_id,
            session_id,
            conversation_id: binding.conversation_id,
            placement_id: binding.placement_id.clone(),
            generation: binding.generation,
            orchestrator_id: "workspace-machine".into(),
            connection_id: RequestId::new(),
            expires_at_unix_seconds: u64::MAX,
        }),
    }));
    let row = server
        .store
        .get("session_workspaces", &session_id.to_string())
        .await
        .unwrap()
        .unwrap();
    server
        .save(
            "session_workspaces",
            &session_id.to_string(),
            Some(row.revision),
            &binding,
        )
        .await
        .unwrap();
    let prepared = |commit: String| HarnessEvent::WorkspacePrepared {
        workspace: WorkspacePrepared {
            workspace_id: id.clone(),
            placement_id: binding.placement_id.clone(),
            generation: binding.generation,
            commit,
        },
    };
    assert!(matches!(
        server
            .workspace_event_changes("workspace-machine", &session, &prepared("c".repeat(40)))
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(
        server
            .workspace_event_changes("workspace-machine", &session, &prepared("a".repeat(40)))
            .await
            .is_ok()
    );
}

async fn advertise_git(server: &mochiba_state::Gatehouse) -> Machine {
    let (doc, mut machine): (_, Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();
    machine.workspace_git_origins = vec!["https://git.example.invalid".into()];
    server
        .save("machines", &machine.id, Some(doc.revision), &machine)
        .await
        .unwrap();
    machine
}

async fn save_git_workspace(
    server: &mochiba_state::Gatehouse,
    actor: &mochiba_state::Principal,
    profile: &mochiba_state::Profile,
) {
    let mut workspace = super::definition(actor.actor_id, profile.id);
    workspace.id = "git-project".into();
    workspace.source = WorkspaceSource::Git {
        repository: "https://git.example.invalid/team/project.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    server.put_workspace(actor, None, workspace).await.unwrap();
}

#[tokio::test]
async fn forge_rights_recheck_actor_profile_session_and_workspace_even_after_creation() {
    use gatehouse_wire::{ForgePermission, SessionAction};
    let (_dir, mut server, actor, mut profile) = fixture().await;
    profile.allowed_actions.extend([
        SessionAction::BrowseFiles,
        SessionAction::WriteFiles,
        SessionAction::Terminal,
    ]);
    server
        .put_profile(&actor, Some(1), profile.clone())
        .await
        .unwrap();
    save_git_workspace(&server, &actor, &profile).await;
    advertise_git(&server).await;
    let launch = request(&actor, &profile);
    let id = launch.envelope.request.session_id;
    server
        .start_workspace(&actor, "git-project", launch)
        .await
        .unwrap();
    let grant = serde_json::json!({"kind":"git","repository":"https://git.example.invalid/team/project.git","actor":actor.actor_id,"profile":profile.id,"permissions":["push"],"push_username":"fixture","push_token_file":"/run/secrets/fixture"});
    server.forges = std::sync::Arc::new(
        mochiba_forge::Registry::parse(&serde_json::to_vec(&[grant]).unwrap()).unwrap(),
    );
    let own = server
        .forge_connection(&actor, id, true)
        .await
        .unwrap()
        .unwrap();
    assert!(own.permissions.contains(&ForgePermission::Push));
    let mut unrelated = actor.clone();
    unrelated.actor_id = gatehouse_wire::ActorId::new();
    assert!(
        server
            .forge_connection(&unrelated, id, false)
            .await
            .is_err()
    );
    let mut ws = server.workspace(&actor, "git-project").await.unwrap();
    ws.value.enabled = false;
    server
        .put_workspace(&actor, Some(ws.revision), ws.value)
        .await
        .unwrap();
    assert!(server.forge_connection(&actor, id, false).await.is_err());
}
