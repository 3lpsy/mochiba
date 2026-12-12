use gatehouse_wire::*;
use mochiba_providers::ProviderService;
use mochiba_providers::{Provider, ProviderAccount, ProviderKind, ProviderModel};
use mochiba_sessions::{SessionPolicy, SessionProviderLaunch};
use mochiba_state::{Gatehouse, Principal, Profile};
use std::sync::Arc;

pub(crate) async fn fixture() -> (
    tempfile::TempDir,
    Gatehouse,
    Principal,
    StartSessionEnvelope,
    RequestId,
) {
    let (directory, server, actor, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("key"))
        .await
        .unwrap();
    let server = server.with_vault(Arc::new(vault));
    let mut profile = mochiba_testkit::profile();
    profile.harnesses = HarnessKind::ALL.into();
    profile.acp_agent_ids.insert("cursor".into());
    profile.approval_policies.insert(ApprovalPolicy::OnRequest);
    profile
        .allowed_actions
        .extend([SessionAction::BrowseFiles, SessionAction::CreateFiles]);
    server
        .put_profile(&actor, None, profile.clone())
        .await
        .unwrap();
    provider(&server, &actor, &profile).await;
    let connection = RequestId::new();
    let machine = mochiba_state::Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: std::collections::BTreeMap::new(),
        id: "switch-machine".into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "test".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: Some(RequestId::new()),
        connection_id: Some(connection),
        capacity: 16,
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
    let start = start(&actor, profile);
    server
        .start_with_provider(&actor, &machine.id, start.clone(), "gateway-account")
        .await
        .unwrap();
    (directory, server, actor, start, connection)
}
fn start(actor: &Principal, profile: Profile) -> StartSessionEnvelope {
    StartSessionEnvelope {
        actor_id: actor.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/project".into(),
            execution: profile.execution,
            options: HarnessOptions {
                model: Some("test-model".into()),
                approval_policy: ApprovalPolicy::Untrusted,
                allowed_approval_policies: profile.approval_policies.clone(),
                ..Default::default()
            },
            assets: profile.assets,
            allowed_actions: profile.allowed_actions,
        },
    }
}

async fn provider(server: &Gatehouse, actor: &Principal, profile: &Profile) {
    server
        .put_provider(
            actor,
            None,
            Provider {
                id: "gateway".into(),
                label: "Test gateway".into(),
                kind: ProviderKind::OpenAiApi,
                endpoint: None,
                bedrock: None,
                enabled: true,
                endpoints: vec![
                    ProviderConnection {
                        protocol: ProviderProtocol::AnthropicMessages,
                        url: "https://gateway.example/v1".into(),
                    },
                    ProviderConnection {
                        protocol: ProviderProtocol::OpenAiResponses,
                        url: "https://gateway.example/v1".into(),
                    },
                ],
                models: vec![
                    ProviderModel {
                        id: "test-model".into(),
                        label: "Test".into(),
                    },
                    ProviderModel {
                        id: "test-model-2".into(),
                        label: "Test 2".into(),
                    },
                ],
            },
        )
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .put(
            gatehouse_vault::Access {
                actor_id: actor.actor_id,
                is_admin: true,
            },
            gatehouse_vault::CredentialMetadata {
                git: None,
                id: "gateway-key".into(),
                label: "Test key".into(),
                owner: CredentialOwner::User(actor.actor_id),
                is_active: true,
                ai: Some(AiCredentialBinding {
                    provider_id: "gateway".into(),
                    kind: AiCredentialKind::ApiKey,
                }),
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![
                    HarnessKind::Claude,
                    HarnessKind::Codex,
                    HarnessKind::OpenCode,
                ],
                allowed_environment_names: vec![
                    "ANTHROPIC_API_KEY".into(),
                    "OPENAI_API_KEY".into(),
                ],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::HarnessEnvironment,
                    recipient: "provider".into(),
                }],
            },
            orch_runtime::SecretString::new("mock-key"),
            None,
        )
        .await
        .unwrap();
    server
        .put_provider_account(
            actor,
            None,
            ProviderAccount {
                id: "gateway-account".into(),
                label: "Test account".into(),
                provider_id: "gateway".into(),
                owner: CredentialOwner::User(actor.actor_id),
                enabled: true,
                credential_id: "gateway-key".into(),
                allowed_profiles: vec![profile.id],
            },
        )
        .await
        .unwrap();
}
