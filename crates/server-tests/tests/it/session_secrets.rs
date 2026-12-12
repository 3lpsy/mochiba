use mochiba_accounts::UserAccounts;
use mochiba_sessions::{SessionAdmission, SessionPolicy, SessionSecrets};
use std::{collections::BTreeSet, sync::Arc};

use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, HarnessKind, ProfileId, ProfileSecretBinding,
    SessionId,
};
use mochiba_state::{Gatehouse, Principal, Profile};

async fn fixture() -> (tempfile::TempDir, Gatehouse, Principal, Profile) {
    let (directory, server, admin, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault =
        gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("vault.key"))
            .await
            .unwrap();
    let server = server.with_vault(Arc::new(vault));
    let profile = Profile {
        id: ProfileId::new(),
        name: "Development".into(),
        harnesses: [HarnessKind::Claude, HarnessKind::Codex].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: gatehouse_wire::ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [gatehouse_wire::SessionAction::Start].into(),
        approval_policies: [gatehouse_wire::ApprovalPolicy::Untrusted].into(),
        skill_ids: BTreeSet::new(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: vec![],
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    };
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .put(
            access(&admin),
            gatehouse_vault::CredentialMetadata {
                git: None,
                ai: None,
                id: "deployment-token".into(),
                label: "Deployment token".into(),
                owner: CredentialOwner::User(admin.actor_id),
                is_active: true,
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![HarnessKind::Claude, HarnessKind::Codex],
                allowed_environment_names: vec!["DEPLOY_TOKEN".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::HarnessEnvironment,
                    recipient: "harness".into(),
                }],
            },
            orch_runtime::SecretString::new("mock-private-deployment-token"),
            None,
        )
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
fn binding() -> ProfileSecretBinding {
    ProfileSecretBinding {
        credential_id: "deployment-token".into(),
        environment_name: "DEPLOY_TOKEN".into(),
        harnesses: [HarnessKind::Claude, HarnessKind::Codex].into(),
        delivery: gatehouse_wire::CredentialDeliveryMode::default(),
        credential_slot: None,
    }
}

#[tokio::test]
async fn bindings_require_secret_profile_harness_and_delivery_authority() {
    let (_dir, server, admin, mut profile) = fixture().await;
    profile.secret_bindings.push(binding());
    server
        .ensure_profile_secrets(&admin, &profile)
        .await
        .unwrap();
    let requests = server
        .profile_secret_requests(&admin, &profile, HarnessKind::Claude, SessionId::new())
        .await
        .unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].environment_name, "DEPLOY_TOKEN");
    assert_eq!(
        server
            .profile_secret_requests(&admin, &profile, HarnessKind::Codex, SessionId::new())
            .await
            .unwrap()
            .len(),
        1
    );
    let mut reserved = binding();
    for name in ["ANTHROPIC_BASE_URL", "GEMINI_API_KEY"] {
        reserved.environment_name = name.into();
        assert!(gatehouse_wire::EnsureValid::ensure_valid(&reserved).is_err());
        profile.secret_bindings[0] = reserved.clone();
        assert!(matches!(
            server
                .profile_secret_requests(&admin, &profile, HarnessKind::Codex, SessionId::new())
                .await,
            Err(mochiba_state::ServerError::Invalid)
        ));
    }
    profile.secret_bindings[0].environment_name = "OTHER_TOKEN".into();
    assert!(
        server
            .ensure_profile_secrets(&admin, &profile)
            .await
            .is_err()
    );
    profile.secret_bindings[0] = binding();
    profile.id = ProfileId::new();
    assert!(
        server
            .ensure_profile_secrets(&admin, &profile)
            .await
            .is_err()
    );
    profile.id = server
        .vault()
        .unwrap()
        .get(access(&admin), "deployment-token")
        .await
        .unwrap()
        .metadata
        .allowed_profiles[0];
    profile.secret_bindings[0]
        .harnesses
        .insert(HarnessKind::OpenCode);
    assert!(
        server
            .ensure_profile_secrets(&admin, &profile)
            .await
            .is_err()
    );
    profile.secret_bindings[0] = binding();
    profile.secret_bindings.push(binding());
    assert!(
        server
            .ensure_profile_secrets(&admin, &profile)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn profile_launch_does_not_grant_access_to_another_users_secret() {
    let (_dir, server, admin, mut profile) = fixture().await;
    profile.secret_bindings.push(binding());
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            mochiba_accounts::CreateUser {
                principal: user.clone(),
                username: "other-user".into(),
                password: Some("mock-password-long".into()),
            },
        )
        .await
        .unwrap();
    assert!(
        server
            .profile_secret_requests(&user, &profile, HarnessKind::Claude, SessionId::new())
            .await
            .is_err()
    );
    let mut record = server
        .vault()
        .unwrap()
        .get(access(&admin), "deployment-token")
        .await
        .unwrap();
    record.metadata.allowed_deliveries = vec![gatehouse_vault::Delivery {
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "provider".into(),
    }];
    server
        .vault()
        .unwrap()
        .update_metadata(access(&admin), record.metadata, record.revision)
        .await
        .unwrap();
    assert!(
        server
            .ensure_profile_secrets(&admin, &profile)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn accepted_session_retries_keep_its_original_secret_bindings() {
    let (_dir, server, admin, mut profile) = fixture().await;
    profile.secret_bindings.push(binding());
    let document = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    server
        .put_profile(&admin, Some(document.revision), profile.clone())
        .await
        .unwrap();
    let machine = mochiba_state::Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: std::collections::BTreeMap::new(),
        id: "machine".into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "test".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: None,
        connection_id: None,
        capacity: 8,
        capabilities: BTreeSet::new(),
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", "machine", None, &machine)
        .await
        .unwrap();
    let session_id = SessionId::new();
    let envelope = gatehouse_wire::StartSessionEnvelope {
        actor_id: admin.actor_id,
        idempotency_key: gatehouse_wire::CommandId::new(),
        request: gatehouse_wire::StartSessionRequest {
            session_id,
            owner_id: admin.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/project".into(),
            execution: profile.execution.clone(),
            options: gatehouse_wire::HarnessOptions {
                approval_policy: gatehouse_wire::ApprovalPolicy::Untrusted,
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    server
        .start_session(&admin, "machine", envelope.clone())
        .await
        .unwrap();
    let original = server
        .session(&admin, &session_id.to_string())
        .await
        .unwrap();
    assert_eq!(original.value.profile_credential_requests.len(), 1);
    assert!(original.value.credential_requests.is_empty());
    let document = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    profile.secret_bindings.clear();
    server
        .put_profile(&admin, Some(document.revision), profile)
        .await
        .unwrap();
    server
        .start_session(&admin, "machine", envelope)
        .await
        .unwrap();
    let replay = server
        .session(&admin, &session_id.to_string())
        .await
        .unwrap();
    assert_eq!(replay.revision, original.revision);
    assert_eq!(replay.value.profile_credential_requests.len(), 1);
    assert!(
        !serde_json::to_string(&replay.value)
            .unwrap()
            .contains("mock-private-deployment-token")
    );
}
