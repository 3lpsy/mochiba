use gatehouse_wire::*;
use gatehouse_workspace::{AcquisitionRoute, WorkspaceSource};
use mochiba_sessions::SessionWorkspace;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError};
use mochiba_workspaces::{WorkspaceBindings, WorkspaceCredentials, WorkspaceService};

pub(crate) async fn fixture() -> (
    tempfile::TempDir,
    Gatehouse,
    Principal,
    Profile,
    WorkspaceBinding,
    Machine,
) {
    let (directory, server, actor, profile) = super::launch::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("key"))
        .await
        .unwrap();
    let server = server.with_vault(std::sync::Arc::new(vault));
    let repository = "https://git.example.invalid/project.git";
    server
        .vault()
        .unwrap()
        .put(
            access(&actor),
            gatehouse_vault::CredentialMetadata {
                id: "workspace-git-key".into(),
                label: "Git fixture".into(),
                owner: CredentialOwner::User(actor.actor_id),
                is_active: true,
                ai: None,
                git: Some(GitCredentialBinding {
                    repository: repository.into(),
                    kind: GitCredentialKind::HttpsToken,
                }),
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["GIT_AUTH".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::AssetFetch,
                    recipient: git_credential_recipient(repository).unwrap(),
                }],
            },
            orch_runtime::SecretString::new(
                r#"{"kind":"https_token","username":"fixture","token":"synthetic-git-token"}"#,
            ),
            None,
        )
        .await
        .unwrap();
    let mut workspace = super::definition(actor.actor_id, profile.id);
    workspace.id = "private-git".into();
    workspace.source = WorkspaceSource::Git {
        repository: repository.into(),
        reference: "main".into(),
        credential_id: Some("workspace-git-key".into()),
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    let (_, mut machine): (_, Machine) = server
        .document("machines", "workspace-machine")
        .await
        .unwrap();
    machine.id = RequestId::new().to_string();
    workspace.placement = gatehouse_workspace::PlacementPolicy::Orchestrator {
        machine_id: machine.id.clone(),
    };
    machine.workspace_git_origins = vec!["https://git.example.invalid".into()];
    machine.is_workspace_git_credentials_available = true;
    server
        .save("machines", &machine.id, None, &machine)
        .await
        .unwrap();
    server
        .connections
        .lock()
        .await
        .insert(machine.id.clone(), machine.connection_id.unwrap());
    server.put_workspace(&actor, None, workspace).await.unwrap();
    let launch = super::launch::request(&actor, &profile);
    let id = launch.envelope.request.session_id;
    server
        .start_workspace(&actor, "private-git", launch)
        .await
        .unwrap();
    let binding = server.workspace_session_binding(id).await.unwrap().unwrap();
    (directory, server, actor, profile, binding, machine)
}
fn access(actor: &Principal) -> gatehouse_vault::Access {
    gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    }
}

#[tokio::test]
async fn private_git_redemption_rechecks_exact_assignment_current_connection_and_revocation() {
    let (_directory, server, actor, _profile, binding, machine) = fixture().await;
    let connection = machine.connection_id.unwrap();
    assert!(
        server
            .redeem_workspace_git(&machine.id, connection, &binding)
            .await
            .unwrap()
            .expose_secret()
            .contains("synthetic-git-token")
    );
    for variant in 0..5 {
        let mut wrong = binding.clone();
        match variant {
            0 => wrong.actor_id = ActorId::new(),
            1 => wrong.placement_id = "different-placement".into(),
            2 => wrong.generation += 1,
            3 => {
                wrong.git.as_mut().unwrap().repository =
                    "https://git.example.invalid/other.git".into();
            }
            _ => {
                wrong
                    .git
                    .as_mut()
                    .unwrap()
                    .credential
                    .as_mut()
                    .unwrap()
                    .expires_at_unix_seconds = 1;
            }
        }
        assert!(
            server
                .redeem_workspace_git(&machine.id, connection, &wrong)
                .await
                .is_err()
        );
    }
    assert!(
        server
            .redeem_workspace_git(&machine.id, RequestId::new(), &binding)
            .await
            .is_err()
    );
    let metadata = server
        .vault()
        .unwrap()
        .get(access(&actor), "workspace-git-key")
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .set_active(
            access(&actor),
            "workspace-git-key",
            false,
            metadata.revision,
        )
        .await
        .unwrap();
    assert!(
        server
            .redeem_workspace_git(&machine.id, connection, &binding)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn private_git_requires_broker_advertisement_and_stops_redeeming_when_ready() {
    let (_directory, server, _actor, _profile, binding, machine) = fixture().await;
    let connection = machine.connection_id.unwrap();
    let (row, mut saved): (_, Machine) = server.document("machines", &machine.id).await.unwrap();
    saved.is_workspace_git_credentials_available = false;
    server
        .save("machines", &machine.id, Some(row.revision), &saved)
        .await
        .unwrap();
    assert!(matches!(
        server
            .redeem_workspace_git(&machine.id, connection, &binding)
            .await,
        Err(ServerError::Unavailable)
    ));
    saved.is_workspace_git_credentials_available = true;
    server
        .save("machines", &machine.id, Some(row.revision + 1), &saved)
        .await
        .unwrap();
    let (row, mut placement): (_, mochiba_workspaces::StoredPlacement) = server
        .document("workspace_placements", &binding.workspace_id)
        .await
        .unwrap();
    placement.is_ready = true;
    placement.placement.checked_out_commit = Some("a".repeat(40));
    server
        .save(
            "workspace_placements",
            &binding.workspace_id,
            Some(row.revision),
            &placement,
        )
        .await
        .unwrap();
    assert!(matches!(
        server
            .redeem_workspace_git(&machine.id, connection, &binding)
            .await,
        Err(ServerError::Forbidden)
    ));
}
