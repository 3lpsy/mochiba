use gatehouse_wire::ActorId;
use gatehouse_workspace::{
    Durability, PlacementPolicy, PromoteWorkspace, TransferPolicy, Workspace, WorkspaceAccess,
    WorkspaceSource,
};
use mochiba_accounts::CreateUser;
use mochiba_accounts::UserAccounts;
use mochiba_sessions::SessionPolicy;
use mochiba_state::{Principal, ServerError};
use mochiba_workspaces::{WorkspaceAdmissionService, WorkspaceService, WorkspaceWorktrees};

pub(crate) mod credentials;
mod git;
pub(crate) mod launch;
mod lifecycle;

pub(crate) fn definition(owner: ActorId, profile: gatehouse_wire::ProfileId) -> Workspace {
    Workspace {
        id: "workspace-test".into(),
        label: "Scratch".into(),
        owner_id: owner,
        enabled: true,
        allowed_profiles: [profile].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Scratch,
        placement: PlacementPolicy::Eligible {
            machine_ids: std::collections::BTreeSet::default(),
        },
        transfer: TransferPolicy::default(),
    }
}

#[tokio::test]
async fn workspace_sharing_does_not_grant_management_and_revocation_hides_it() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "workspace-member".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let mut value = definition(admin.actor_id, profile.id);
    server
        .put_workspace(&admin, None, value.clone())
        .await
        .unwrap();
    assert!(matches!(
        server.workspace(&user, &value.id).await,
        Err(ServerError::NotFound)
    ));
    assert!(server.workspaces(&user).await.unwrap().is_empty());
    value.access.users.insert(user.actor_id);
    server
        .put_workspace(&admin, Some(1), value.clone())
        .await
        .unwrap();
    assert_eq!(
        server.workspace(&user, &value.id).await.unwrap().revision,
        2
    );
    assert!(matches!(
        server.put_workspace(&user, Some(2), value.clone()).await,
        Err(ServerError::Forbidden)
    ));
    assert!(matches!(
        server
            .promote_workspace(
                &user,
                &value.id,
                PromoteWorkspace {
                    expected_revision: 2,
                    label: "Mine".into()
                }
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    value.access.users.clear();
    server
        .put_workspace(&admin, Some(2), value.clone())
        .await
        .unwrap();
    assert!(matches!(
        server.workspace(&user, &value.id).await,
        Err(ServerError::NotFound)
    ));
}

#[tokio::test]
async fn scratch_promotion_preserves_identity_and_source_and_rejects_stale_changes() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let value = definition(admin.actor_id, profile.id);
    server
        .put_workspace(&admin, None, value.clone())
        .await
        .unwrap();
    let saved = server
        .promote_workspace(
            &admin,
            &value.id,
            PromoteWorkspace {
                expected_revision: 1,
                label: "Keep this project".into(),
            },
        )
        .await
        .unwrap();
    assert_eq!(saved.value.id, value.id);
    assert_eq!(saved.value.placement, value.placement);
    assert_eq!(saved.value.source, value.source);
    assert_eq!(saved.value.durability, Durability::Persistent);
    assert_eq!(saved.revision, 2);
    assert!(matches!(
        server
            .put_workspace(&admin, Some(1), saved.value.clone())
            .await,
        Err(ServerError::Conflict)
    ));
    let mut changed = saved.value;
    changed.placement = PlacementPolicy::Orchestrator {
        machine_id: "another-machine".into(),
    };
    assert!(matches!(
        server.put_workspace(&admin, Some(2), changed).await,
        Err(ServerError::Conflict)
    ));
}

#[tokio::test]
async fn workspace_api_requires_auth_and_returns_only_visible_records() {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;
    let (_dir, server, admin, token) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let router = mochiba_router::router(server);
    assert_eq!(
        router
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/workspaces")
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let value = definition(admin.actor_id, profile.id);
    let response = router
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/workspaces/workspace-test")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::json!({"expected_revision":null,"value":value}).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        router
            .oneshot(
                Request::builder()
                    .uri("/api/v1/workspaces")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
}

async fn vault_fixture() -> (
    tempfile::TempDir,
    mochiba_state::Gatehouse,
    Principal,
    mochiba_state::Profile,
) {
    let (directory, server, admin, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("key"))
        .await
        .unwrap();
    let server = server.with_vault(std::sync::Arc::new(vault));
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    (directory, server, admin, profile)
}
fn access(actor: &Principal) -> gatehouse_vault::Access {
    gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    }
}
async fn create_member(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    profile: gatehouse_wire::ProfileId,
) -> Principal {
    let member = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: member.clone(),
                username: format!("member-{}", member.actor_id),
                password: None,
            },
        )
        .await
        .unwrap();
    member
}
async fn git_credential(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    workspace: &Workspace,
    recipient: String,
) {
    server
        .vault()
        .unwrap()
        .put(
            access(admin),
            gatehouse_vault::CredentialMetadata {
                git: None,
                ai: None,
                id: "git-credential".into(),
                label: "Git access".into(),
                owner: gatehouse_wire::CredentialOwner::User(admin.actor_id),
                is_active: true,
                allowed_profiles: workspace.allowed_profiles.iter().copied().collect(),
                allowed_harnesses: vec![gatehouse_wire::HarnessKind::Claude],
                allowed_environment_names: vec!["GIT_TOKEN".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: gatehouse_wire::CredentialPurpose::AssetFetch,
                    recipient,
                }],
            },
            orch_runtime::SecretString::new("mock-git-key"),
            None,
        )
        .await
        .unwrap();
}
fn git_workspace(owner: ActorId, profile: gatehouse_wire::ProfileId) -> Workspace {
    let mut workspace = definition(owner, profile);
    workspace.source = WorkspaceSource::Git {
        repository: "https://git.example.test/team/project.git".into(),
        reference: "main".into(),
        credential_id: Some("git-credential".into()),
        acquisition: gatehouse_workspace::AcquisitionRoute::Gatehouse,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    workspace
}

#[tokio::test]
async fn revoked_dependency_allows_access_narrowing_but_blocks_widening_and_promotion() {
    let (_directory, server, admin, profile) = vault_fixture().await;
    let member = create_member(&server, &admin, profile.id).await;
    let mut second = profile.clone();
    second.id = gatehouse_wire::ProfileId::new();
    server
        .put_profile(&admin, None, second.clone())
        .await
        .unwrap();
    let mut workspace = git_workspace(admin.actor_id, profile.id);
    workspace.allowed_profiles.insert(second.id);
    workspace.access.users.insert(member.actor_id);
    git_credential(
        &server,
        &admin,
        &workspace,
        workspace.git_credential_recipient().unwrap().unwrap(),
    )
    .await;
    server
        .put_workspace(&admin, None, workspace.clone())
        .await
        .unwrap();
    let credential = server
        .vault()
        .unwrap()
        .get(access(&admin), "git-credential")
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .set_active(access(&admin), "git-credential", false, credential.revision)
        .await
        .unwrap();
    workspace.enabled = false;
    workspace.access.users.clear();
    workspace.allowed_profiles.remove(&second.id);
    server
        .put_workspace(&admin, Some(1), workspace.clone())
        .await
        .unwrap();
    assert!(matches!(
        server.workspace(&member, &workspace.id).await,
        Err(ServerError::NotFound)
    ));
    for widened in [
        Workspace {
            enabled: true,
            ..workspace.clone()
        },
        Workspace {
            access: WorkspaceAccess {
                users: [member.actor_id].into(),
                teams: std::collections::BTreeSet::default(),
            },
            ..workspace.clone()
        },
        Workspace {
            allowed_profiles: [profile.id, second.id].into(),
            ..workspace.clone()
        },
    ] {
        assert!(matches!(
            server.put_workspace(&admin, Some(2), widened).await,
            Err(ServerError::Forbidden)
        ));
    }
    assert!(matches!(
        server
            .promote_workspace(
                &admin,
                &workspace.id,
                PromoteWorkspace {
                    expected_revision: 2,
                    label: "Keep".into()
                }
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    assert_eq!(
        server
            .workspace(&admin, &workspace.id)
            .await
            .unwrap()
            .revision,
        2
    );
}

#[tokio::test]
async fn git_credential_requires_the_exact_repository_recipient() {
    let (_directory, server, admin, profile) = vault_fixture().await;
    let workspace = git_workspace(admin.actor_id, profile.id);
    git_credential(
        &server,
        &admin,
        &workspace,
        "some-other-asset-source".into(),
    )
    .await;
    assert!(matches!(
        server.put_workspace(&admin, None, workspace.clone()).await,
        Err(ServerError::Forbidden)
    ));
    let record = server
        .vault()
        .unwrap()
        .get(access(&admin), "git-credential")
        .await
        .unwrap();
    let mut metadata = record.metadata;
    metadata.allowed_deliveries[0].recipient =
        workspace.git_credential_recipient().unwrap().unwrap();
    server
        .vault()
        .unwrap()
        .put(
            access(&admin),
            metadata,
            orch_runtime::SecretString::new("mock-git-key"),
            Some(record.revision),
        )
        .await
        .unwrap();
    server.put_workspace(&admin, None, workspace).await.unwrap();
}

#[tokio::test]
async fn workspace_team_visibility_tracks_membership_and_team_activation() {
    let (_directory, server, admin, profile) = vault_fixture().await;
    let member = create_member(&server, &admin, profile.id).await;
    let mut team = gatehouse_vault::Team {
        id: "workspace-team".into(),
        name: "Workspace team".into(),
        members: [member.actor_id].into(),
        is_active: true,
    };
    server
        .vault()
        .unwrap()
        .create_team(access(&admin), team.clone())
        .await
        .unwrap();
    let mut workspace = definition(admin.actor_id, profile.id);
    workspace.access.teams.insert(team.id.clone());
    server
        .put_workspace(&admin, None, workspace.clone())
        .await
        .unwrap();
    assert!(server.workspace(&member, &workspace.id).await.is_ok());
    team.members.clear();
    server
        .vault()
        .unwrap()
        .update_team(access(&admin), team.clone(), 1)
        .await
        .unwrap();
    assert!(matches!(
        server.workspace(&member, &workspace.id).await,
        Err(ServerError::NotFound)
    ));
    team.members.insert(member.actor_id);
    server
        .vault()
        .unwrap()
        .update_team(access(&admin), team.clone(), 2)
        .await
        .unwrap();
    assert_eq!(server.workspaces(&member).await.unwrap().len(), 1);
    team.is_active = false;
    server
        .vault()
        .unwrap()
        .update_team(access(&admin), team, 3)
        .await
        .unwrap();
    assert!(server.workspaces(&member).await.unwrap().is_empty());
    workspace.access.teams.clear();
    server
        .put_workspace(&admin, Some(1), workspace)
        .await
        .unwrap();
}

#[tokio::test]
async fn derived_worktree_rechecks_parent_and_keeps_retry_identity() {
    let (_tmp, server, owner, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&owner, None, profile.clone())
        .await
        .unwrap();
    let mut workspace = definition(owner.actor_id, profile.id);
    workspace.source = WorkspaceSource::Git {
        repository: "https://example.invalid/team/repo.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: gatehouse_workspace::AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    server
        .put_workspace(&owner, None, workspace.clone())
        .await
        .unwrap();
    let request = gatehouse_workspace::CreateWorktree {
        id: gatehouse_wire::SessionId::new(),
        profile_id: profile.id,
        branch: "feature/notes".into(),
        base: None,
    };
    let derived = server
        .create_worktree(&owner, &workspace.id, request.clone())
        .await
        .unwrap();
    assert_eq!(
        derived,
        server
            .create_worktree(&owner, &workspace.id, request.clone())
            .await
            .unwrap()
    );
    let peer = Principal {
        actor_id: ActorId::new(),
        ..owner.clone()
    };
    assert!(
        server
            .create_worktree(&peer, &workspace.id, request)
            .await
            .is_err()
    );
    workspace.enabled = false;
    server
        .put_workspace(&owner, Some(1), workspace)
        .await
        .unwrap();
    assert!(matches!(
        server
            .ensure_workspace_use(&owner, &derived.id, &profile)
            .await,
        Err(ServerError::Forbidden)
    ));
}

async fn save_shared_machine(server: &mochiba_state::Gatehouse, id: &str, root: &str) {
    let (_, mut machine): (_, mochiba_state::Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();
    machine.id = id.into();
    machine.connection_id = Some(gatehouse_wire::RequestId::new());
    machine
        .shared_storage_roots
        .insert("team-nfs".into(), root.into());
    server
        .save("machines", &machine.id, None, &machine)
        .await
        .unwrap();
}

async fn release_writer_ack(
    server: &mochiba_state::Gatehouse,
    actor: &Principal,
    session_id: gatehouse_wire::SessionId,
) {
    use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand};
    use mochiba_workspaces::WorkspacePlacementService;
    let terminate = orch_control::ServerMessage::Command {
        traceparent: None,
        sequence: 2,
        expires_at_unix_seconds: mochiba_state::now() + 60,
        envelope: CommandEnvelope {
            actor_id: actor.actor_id,
            session_id,
            command_id: CommandId::new(),
            command: HarnessCommand::Terminate,
        },
    };
    let ack = server
        .acknowledge_workspace_placement(&terminate, true, None)
        .await
        .unwrap();
    server.store.apply(ack).await.unwrap();
}

#[tokio::test]
async fn shared_storage_fails_closed_when_no_eligible_machine_mounts_storage() {
    use mochiba_sessions::SessionWorkspace;
    let (_dir, server, actor, profile) = launch::fixture().await;
    let mut workspace = definition(actor.actor_id, profile.id);
    workspace.id = "shared-unmounted".into();
    workspace.durability = Durability::Persistent;
    workspace.placement = PlacementPolicy::SharedStorage {
        storage_id: "team-nfs".into(),
    };
    server
        .put_workspace(&actor, None, workspace.clone())
        .await
        .unwrap();
    assert!(matches!(
        server
            .start_workspace(&actor, &workspace.id, launch::request(&actor, &profile))
            .await,
        Err(ServerError::Unavailable)
    ));

    save_shared_machine(&server, "shared-a", "/mnt/alpha/team-nfs").await;
    let start_spec = mochiba_workspaces::WorkspaceStart {
        id: workspace.id.clone(),
        revision: 1,
    };
    let mut unmounted = launch::request(&actor, &profile).envelope;
    assert!(matches!(
        server
            .prepare_workspace_admission(
                &actor,
                &profile,
                &mut unmounted,
                "workspace-machine",
                Some(&start_spec),
            )
            .await,
        Err(ServerError::Unavailable)
    ));
}

async fn drain_machine(server: &mochiba_state::Gatehouse, id: &str) {
    let (doc, mut machine): (_, mochiba_state::Machine) =
        server.document("machines", id).await.unwrap();
    machine.is_draining = true;
    server
        .save("machines", id, Some(doc.revision), &machine)
        .await
        .unwrap();
}

#[tokio::test]
async fn shared_storage_schedules_across_mounted_machines_with_writer_fencing() {
    use mochiba_sessions::SessionWorkspace;
    use mochiba_workspaces::{
        WorkspaceArtifactsSupport, WorkspaceBindings, WorkspacePlacementService,
    };

    let (_dir, server, actor, profile) = launch::fixture().await;
    let mut workspace = definition(actor.actor_id, profile.id);
    workspace.id = "shared-project".into();
    workspace.durability = Durability::Persistent;
    workspace.placement = PlacementPolicy::SharedStorage {
        storage_id: "team-nfs".into(),
    };
    server
        .put_workspace(&actor, None, workspace.clone())
        .await
        .unwrap();
    save_shared_machine(&server, "shared-a", "/mnt/alpha/team-nfs").await;
    save_shared_machine(&server, "shared-b", "/mnt/beta/team-nfs").await;

    let first = launch::request(&actor, &profile);
    let first_session = first.envelope.request.session_id;
    server
        .start_workspace(&actor, &workspace.id, first)
        .await
        .unwrap();
    let binding_a = server
        .workspace_session_binding(first_session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding_a.storage_id.as_deref(), Some("team-nfs"));
    assert_eq!(binding_a.generation, 1);
    assert_eq!(
        binding_a.path,
        "/mnt/alpha/team-nfs/.gatehouse-workspaces/shared-project"
    );
    let support = server
        .workspace_git_support(&actor, &workspace.id)
        .await
        .unwrap();
    assert_eq!(support.placement_storage_id.as_deref(), Some("team-nfs"));

    let start_spec = mochiba_workspaces::WorkspaceStart {
        id: workspace.id.clone(),
        revision: 1,
    };
    let mut second_env = launch::request(&actor, &profile).envelope;
    assert!(matches!(
        server
            .prepare_workspace_admission(
                &actor,
                &profile,
                &mut second_env,
                "shared-b",
                Some(&start_spec),
            )
            .await,
        Err(ServerError::Conflict)
    ));

    release_writer_ack(&server, &actor, first_session).await;
    drain_machine(&server, "shared-a").await;

    let second = launch::request(&actor, &profile);
    let second_session = second.envelope.request.session_id;
    server
        .start_workspace(&actor, &workspace.id, second)
        .await
        .unwrap();
    let binding_b = server
        .workspace_session_binding(second_session)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding_b.generation, 2);
    assert_eq!(
        binding_b.path,
        "/mnt/beta/team-nfs/.gatehouse-workspaces/shared-project"
    );
    let placement_b = server
        .prepared_workspace_placement(&actor, &workspace.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(placement_b.machine_id, "shared-b");
    assert_eq!(placement_b.generation, 2);
    let session_ws = server
        .session_workspace(&actor, &second_session.to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(session_ws.value.id, workspace.id);
}
