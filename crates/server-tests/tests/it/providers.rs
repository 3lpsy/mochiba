use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, CredentialSubject, HarnessKind, ProfileId,
};
use mochiba_accounts::CreateUser;
use mochiba_accounts::UserAccounts;
use mochiba_providers::ProviderService;
use mochiba_providers::{Provider, ProviderAccount, ProviderKind, ProviderModel};
use mochiba_sessions::SessionProviderLaunch;
use mochiba_sessions::{SessionAdmission, SessionPolicy};
use mochiba_state::{Principal, ServerError};
use std::{os::unix::fs::PermissionsExt, sync::Arc};

pub(crate) async fn fixture() -> (
    tempfile::TempDir,
    mochiba_state::Gatehouse,
    Principal,
    ProviderAccount,
) {
    let (directory, server, admin, _) = mochiba_testkit::fixture().await;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let vault =
        gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("vault.key"))
            .await
            .unwrap();
    let server = server.with_vault(Arc::new(vault));
    let profile_id = ProfileId::new();
    let profile = mochiba_state::Profile {
        id: profile_id,
        name: "test".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: gatehouse_wire::ExecutionTarget::Local {
            identity: gatehouse_wire::SessionIdentity::Daemon,
        },
        runtime: gatehouse_wire::RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [gatehouse_wire::SessionAction::Start].into(),
        approval_policies: [gatehouse_wire::ApprovalPolicy::Untrusted].into(),
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    };
    server.put_profile(&admin, None, profile).await.unwrap();
    server
        .put_provider(
            &admin,
            None,
            Provider {
                endpoints: vec![],
                id: "anthropic".into(),
                label: "Anthropic API".into(),
                kind: ProviderKind::AnthropicApi,
                endpoint: None,
                bedrock: None,
                enabled: true,
                models: vec![ProviderModel {
                    id: "test-model".into(),
                    label: "Test model".into(),
                }],
            },
        )
        .await
        .unwrap();
    let metadata = gatehouse_vault::CredentialMetadata {
        git: None,
        ai: Some(gatehouse_wire::AiCredentialBinding {
            provider_id: "anthropic".into(),
            kind: gatehouse_wire::AiCredentialKind::ApiKey,
        }),
        id: "key-one".into(),
        label: "Account one".into(),
        owner: CredentialOwner::Server,
        is_active: true,
        allowed_profiles: vec![profile_id],
        allowed_harnesses: vec![HarnessKind::Claude],
        allowed_environment_names: vec!["ANTHROPIC_API_KEY".into()],
        allowed_deliveries: vec![gatehouse_vault::Delivery {
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "provider".into(),
        }],
    };
    server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(&admin),
            metadata,
            orch_runtime::SecretString::new("test-secret"),
            None,
        )
        .await
        .unwrap();
    grant_admin(&server, &admin).await;
    let account = ProviderAccount {
        id: "account-one".into(),
        label: "Account one".into(),
        provider_id: "anthropic".into(),
        owner: CredentialOwner::Server,
        enabled: true,
        credential_id: "key-one".into(),
        allowed_profiles: vec![profile_id],
    };
    server
        .put_provider_account(&admin, None, account.clone())
        .await
        .unwrap();
    (directory, server, admin, account)
}

async fn grant_admin(server: &mochiba_state::Gatehouse, admin: &Principal) {
    let record = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(admin), "key-one")
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .grant(
            mochiba_providers::access(admin),
            "key-one",
            gatehouse_vault::UseGrant {
                subject: CredentialSubject::User(admin.actor_id),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            record.revision,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn account_visibility_tracks_current_credential_grants() {
    let (_dir, server, admin, account) = fixture().await;
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: account.allowed_profiles.iter().copied().collect(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "provider-user".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    assert!(server.provider_accounts(&user).await.unwrap().is_empty());
    let vault = server.vault().unwrap();
    let record = vault
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap();
    let grant = gatehouse_vault::UseGrant {
        subject: CredentialSubject::User(user.actor_id),
        is_active: true,
        expires_at_unix_seconds: None,
    };
    let record = vault
        .grant(
            mochiba_providers::access(&admin),
            &account.credential_id,
            grant.clone(),
            record.revision,
        )
        .await
        .unwrap();
    assert_eq!(server.provider_accounts(&user).await.unwrap().len(), 1);
    assert!(matches!(
        server
            .put_provider_account(&user, None, account.clone())
            .await,
        Err(ServerError::Forbidden)
    ));
    vault
        .grant(
            mochiba_providers::access(&admin),
            &account.credential_id,
            gatehouse_vault::UseGrant {
                is_active: false,
                ..grant
            },
            record.revision,
        )
        .await
        .unwrap();
    assert!(server.provider_accounts(&user).await.unwrap().is_empty());
}

#[tokio::test]
async fn provider_updates_use_revisions_and_validate_models() {
    let (_dir, server, admin, _) = fixture().await;
    let mut provider = server.providers(&admin).await.unwrap().pop().unwrap();
    provider.value.label = "Changed".into();
    assert!(matches!(
        server
            .put_provider(&admin, None, provider.value.clone())
            .await,
        Err(ServerError::Conflict)
    ));
    server
        .put_provider(&admin, Some(provider.revision), provider.value.clone())
        .await
        .unwrap();
    provider.value.models.push(provider.value.models[0].clone());
    assert!(matches!(
        server
            .put_provider(&admin, Some(provider.revision + 1), provider.value)
            .await,
        Err(ServerError::Invalid)
    ));
}

#[tokio::test]
async fn selected_account_launch_leases_its_key_and_persists_binding() {
    let (_dir, server, admin, account) = fixture().await;
    let envelope = launch_fixture(&server, &admin, &account).await;
    let session = envelope.request.session_id;
    server
        .start_with_provider(&admin, "machine", envelope.clone(), &account.id)
        .await
        .unwrap();
    let stored = server.session(&admin, &session.to_string()).await.unwrap();
    assert_eq!(
        stored.value.credential_requests[0].credential_id,
        account.credential_id
    );
    let binding = server
        .store
        .get("session_providers", &session.to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.value["account_id"], account.id);
    assert!(
        !serde_json::to_string(&stored.value)
            .unwrap()
            .contains("test-secret")
    );
    server
        .start_with_provider(&admin, "machine", envelope.clone(), &account.id)
        .await
        .unwrap();
    assert!(matches!(
        server
            .start_session(&admin, "machine", envelope.clone())
            .await,
        Err(ServerError::Conflict)
    ));
    let record = server
        .visible_provider_account(&admin, &account.id)
        .await
        .unwrap();
    server
        .put_provider_account(
            &admin,
            Some(record.revision),
            ProviderAccount {
                enabled: false,
                ..account.clone()
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        server
            .start_with_provider(&admin, "machine", envelope, &account.id)
            .await,
        Err(ServerError::Forbidden)
    ));
}

#[tokio::test]
async fn custom_provider_endpoint_validation_rejects_embedded_credentials() {
    let (_dir, server, admin, _) = fixture().await;
    let mut provider = Provider {
        endpoints: vec![],
        id: "custom".into(),
        label: "Custom".into(),
        kind: ProviderKind::OpenAiApi,
        enabled: true,
        models: vec![],
        endpoint: Some("https://models.example.test/v1".into()),
        bedrock: None,
    };
    server
        .put_provider(&admin, None, provider.clone())
        .await
        .unwrap();
    provider.endpoint = Some("https://user:password@models.example.test/v1".into());
    assert!(matches!(
        server.put_provider(&admin, Some(1), provider).await,
        Err(ServerError::Invalid)
    ));
}

/// Starts a session through `account`, which keeps it live until it ends.
pub(crate) async fn start_session(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    account: &ProviderAccount,
) {
    let envelope = launch_fixture(server, admin, account).await;
    server
        .start_with_provider(admin, "machine", envelope, &account.id)
        .await
        .unwrap();
}

async fn launch_fixture(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    account: &ProviderAccount,
) -> gatehouse_wire::StartSessionEnvelope {
    use gatehouse_wire::{CommandId, SessionId};
    let profile_id = account.allowed_profiles[0];
    let (_, profile): (_, mochiba_state::Profile) = server
        .document("profiles", &profile_id.to_string())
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
        profile_id,
        deployment_id: None,
        fingerprint: "test".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: None,
        connection_id: None,
        capacity: 8,
        capabilities: std::collections::BTreeSet::default(),
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", "machine", None, &machine)
        .await
        .unwrap();
    let session = SessionId::new();
    gatehouse_wire::StartSessionEnvelope {
        actor_id: admin.actor_id,
        idempotency_key: CommandId::new(),
        request: gatehouse_wire::StartSessionRequest {
            session_id: session,
            owner_id: admin.actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/project".into(),
            execution: profile.execution,
            options: gatehouse_wire::HarnessOptions {
                model: Some("test-model".into()),
                approval_policy: gatehouse_wire::ApprovalPolicy::Untrusted,
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: profile.allowed_actions,
        },
    }
}

#[tokio::test]
async fn native_subscription_account_leases_file_references_only() {
    let (_dir, server, admin, mut account) = fixture().await;
    let record = server.providers(&admin).await.unwrap().pop().unwrap();
    server
        .put_provider(
            &admin,
            None,
            Provider {
                id: "native-claude".into(),
                kind: ProviderKind::ClaudeSubscription,
                ..record.value
            },
        )
        .await
        .unwrap();
    let credential = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap();
    let mut metadata = credential.metadata;
    metadata.ai = Some(gatehouse_wire::AiCredentialBinding {
        provider_id: "native-claude".into(),
        kind: gatehouse_wire::AiCredentialKind::ClaudeSubscription,
    });
    metadata.allowed_environment_names = vec!["HARNESS_AUTH_FILE".into()];
    metadata.allowed_deliveries = vec![gatehouse_vault::Delivery {
        purpose: CredentialPurpose::HarnessAuthFile,
        recipient: "claude".into(),
    }];
    server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(&admin),
            metadata,
            orch_runtime::SecretString::new(
                r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"mock-native-account"}}"#,
            ),
            Some(credential.revision),
        )
        .await
        .unwrap();
    let revision = server
        .store
        .get("provider_accounts", &account.id)
        .await
        .unwrap()
        .unwrap()
        .revision;
    account.provider_id = "native-claude".into();
    server
        .put_provider_account(&admin, Some(revision), account.clone())
        .await
        .unwrap();
    let envelope = launch_fixture(&server, &admin, &account).await;
    server
        .start_with_provider(&admin, "machine", envelope.clone(), &account.id)
        .await
        .unwrap();
    let session = server
        .session(&admin, &envelope.request.session_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        session.value.credential_requests[0].purpose,
        CredentialPurpose::HarnessAuthFile
    );
    assert_eq!(
        session.value.credential_requests[0].environment_name,
        "HARNESS_AUTH_FILE"
    );
    assert!(
        !serde_json::to_string(&session.value)
            .unwrap()
            .contains("mock-native-account")
    );
}

#[tokio::test]
async fn bound_provider_destinations_are_immutable_and_types_are_enforced() {
    let (_dir, server, admin, account) = fixture().await;
    let provider = server.providers(&admin).await.unwrap().pop().unwrap();
    let mut changed = provider.value.clone();
    changed.endpoints = vec![gatehouse_wire::ProviderConnection {
        protocol: gatehouse_wire::ProviderProtocol::AnthropicMessages,
        url: "https://different.example.test".into(),
    }];
    assert!(matches!(
        server
            .put_provider(&admin, Some(provider.revision), changed)
            .await,
        Err(ServerError::Conflict)
    ));
    let credential = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap();
    let mut wrong = credential.metadata.clone();
    wrong.ai.as_mut().unwrap().kind = gatehouse_wire::AiCredentialKind::CodexSubscription;
    assert!(
        server
            .vault()
            .unwrap()
            .put(
                mochiba_providers::access(&admin),
                wrong,
                orch_runtime::SecretString::new("test-key"),
                Some(credential.revision)
            )
            .await
            .is_err()
    );
    let mut legacy = credential.metadata;
    legacy.ai = None;
    server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(&admin),
            legacy,
            orch_runtime::SecretString::new("test-key"),
            Some(credential.revision),
        )
        .await
        .unwrap();
    let revision = server
        .store
        .get("provider_accounts", &account.id)
        .await
        .unwrap()
        .unwrap()
        .revision;
    server
        .put_provider_account(&admin, Some(revision), account.clone())
        .await
        .unwrap();
    let mut new = account;
    new.id = "legacy-copy".into();
    assert!(matches!(
        server.put_provider_account(&admin, None, new).await,
        Err(ServerError::Invalid)
    ));
}

#[tokio::test]
async fn one_gateway_key_routes_by_protocol_and_cannot_be_used_without_its_account() {
    let (_dir, server, admin, mut account) = fixture().await;
    let provider = gateway_provider();
    server.put_provider(&admin, None, provider).await.unwrap();
    let credential = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap();
    let mut metadata = credential.metadata;
    metadata.ai.as_mut().unwrap().provider_id = "gateway".into();
    metadata.allowed_harnesses = vec![
        HarnessKind::Claude,
        HarnessKind::Codex,
        HarnessKind::OpenCode,
    ];
    metadata.allowed_environment_names = vec!["ANTHROPIC_API_KEY".into(), "OPENAI_API_KEY".into()];
    server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(&admin),
            metadata,
            orch_runtime::SecretString::new("gateway-key"),
            Some(credential.revision),
        )
        .await
        .unwrap();
    account.id = "gateway-account".into();
    account.provider_id = "gateway".into();
    server
        .put_provider_account(&admin, None, account.clone())
        .await
        .unwrap();
    let mut envelope = launch_fixture(&server, &admin, &account).await;
    envelope.request.options.model = None;
    let lease = gatehouse_vault::LeaseRequest {
        credential_id: account.credential_id.clone(),
        session_id: envelope.request.session_id,
        environment_name: "ANTHROPIC_API_KEY".into(),
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "provider".into(),
        ttl_seconds: 60,
    };
    assert!(
        server
            .start_with_credentials(&admin, "machine", envelope.clone(), vec![lease])
            .await
            .is_err()
    );
    // The failed unbound request must not leave a session behind.
    assert!(
        server
            .store
            .get("sessions", &envelope.request.session_id.to_string())
            .await
            .unwrap()
            .is_none()
    );
    envelope.request.session_id = gatehouse_wire::SessionId::new();
    envelope.idempotency_key = gatehouse_wire::CommandId::new();
    server
        .start_with_provider(&admin, "machine", envelope.clone(), &account.id)
        .await
        .unwrap();
    let session = server
        .session(&admin, &envelope.request.session_id.to_string())
        .await
        .unwrap();
    assert_eq!(
        session
            .value
            .start
            .request
            .options
            .provider_endpoint
            .as_ref()
            .unwrap()
            .protocol,
        Some(gatehouse_wire::ProviderProtocol::AnthropicMessages)
    );
    assert_eq!(
        session.value.credential_requests[0].environment_name,
        "ANTHROPIC_API_KEY"
    );
    assert_eq!(
        session.value.start.request.options.model.as_deref(),
        Some("gateway-model")
    );
}

#[tokio::test]
async fn inactive_credential_without_an_account_still_pins_its_provider_destination() {
    let (_dir, server, admin, account) = fixture().await;
    let mut provider = server.providers(&admin).await.unwrap().pop().unwrap().value;
    provider.id = "unassigned-provider".into();
    server
        .put_provider(&admin, None, provider.clone())
        .await
        .unwrap();
    let mut metadata = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap()
        .metadata;
    metadata.id = "unassigned-key".into();
    metadata.is_active = false;
    metadata.ai.as_mut().unwrap().provider_id = provider.id.clone();
    server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(&admin),
            metadata,
            orch_runtime::SecretString::new("key"),
            None,
        )
        .await
        .unwrap();
    let revision = server
        .store
        .get("providers", &provider.id)
        .await
        .unwrap()
        .unwrap()
        .revision;
    let bearer = format!("Bearer {}", "a".repeat(64));
    let (status, _, response) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        "GET",
        "/api/v1/providers",
        &[("authorization", &bearer)],
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    let listed = response
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["value"]["id"] == provider.id)
        .unwrap();
    assert_eq!(listed["value"]["is_destination_locked"], true);
    provider.endpoints = vec![gatehouse_wire::ProviderConnection {
        protocol: gatehouse_wire::ProviderProtocol::AnthropicMessages,
        url: "https://other.example.test".into(),
    }];
    assert!(matches!(
        server.put_provider(&admin, Some(revision), provider).await,
        Err(ServerError::Conflict)
    ));
}

fn gateway_provider() -> Provider {
    Provider {
        id: "gateway".into(),
        label: "Gateway".into(),
        kind: ProviderKind::OpenAiApi,
        enabled: true,
        models: vec![ProviderModel {
            id: "gateway-model".into(),
            label: "Gateway model".into(),
        }],
        endpoint: None,
        bedrock: None,
        endpoints: vec![
            gatehouse_wire::ProviderConnection {
                protocol: gatehouse_wire::ProviderProtocol::AnthropicMessages,
                url: "https://gateway.example.test/anthropic".into(),
            },
            gatehouse_wire::ProviderConnection {
                protocol: gatehouse_wire::ProviderProtocol::OpenAiResponses,
                url: "https://gateway.example.test/v1".into(),
            },
        ],
    }
}

#[tokio::test]
async fn ai_key_harnesses_require_the_matching_environment_name() {
    let (_dir, server, admin, account) = fixture().await;
    server
        .put_provider(&admin, None, gateway_provider())
        .await
        .unwrap();
    let record = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap();
    let mut metadata = record.metadata;
    metadata.ai.as_mut().unwrap().provider_id = "gateway".into();
    metadata.allowed_harnesses = vec![HarnessKind::Claude];
    metadata.allowed_environment_names = vec!["OPENAI_API_KEY".into()];
    assert!(
        server
            .vault()
            .unwrap()
            .put(
                mochiba_providers::access(&admin),
                metadata,
                orch_runtime::SecretString::new("key"),
                Some(record.revision)
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn visible_account_reports_use_permission_separately_and_preserves_write_shape() {
    let (_dir, server, admin, account) = fixture().await;
    let record = server
        .vault()
        .unwrap()
        .get(mochiba_providers::access(&admin), &account.credential_id)
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .grant(
            mochiba_providers::access(&admin),
            &account.credential_id,
            gatehouse_vault::UseGrant {
                subject: CredentialSubject::User(admin.actor_id),
                is_active: false,
                expires_at_unix_seconds: None,
            },
            record.revision,
        )
        .await
        .unwrap();
    assert_eq!(server.provider_accounts(&admin).await.unwrap().len(), 1);
    let bearer = format!("Bearer {}", "a".repeat(64));
    let headers = [("authorization", bearer.as_str())];
    let (status, _, list) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        "GET",
        "/api/v1/provider-accounts",
        &headers,
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(list[0]["is_credential_usable"], false);
    assert!(list[0]["value"].get("is_credential_usable").is_none());
    let path = format!("/api/v1/provider-accounts/{}/models", account.id);
    let (status, _, catalog) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        "GET",
        &path,
        &headers,
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(status, axum::http::StatusCode::OK);
    assert_eq!(catalog["is_launch_supported"], false);
    grant_admin(&server, &admin).await;
    let (_, _, list) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        "GET",
        "/api/v1/provider-accounts",
        &headers,
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(list[0]["is_credential_usable"], true);
    let (_, _, catalog) = mochiba_testkit::send(
        mochiba_router::router(server.clone()),
        "GET",
        &path,
        &headers,
        serde_json::Value::Null,
    )
    .await;
    assert_eq!(catalog["is_launch_supported"], true);
    let saved = server
        .store
        .get("provider_accounts", &account.id)
        .await
        .unwrap()
        .unwrap();
    assert!(saved.value.get("is_credential_usable").is_none());
}

struct MapBroker(std::collections::BTreeMap<String, orch_runtime::SecretString>);

impl orch_secrets::CredentialBroker for MapBroker {
    fn redeem(
        &self,
        lease: &gatehouse_wire::CredentialLease,
        _: &orch_secrets::SessionCredentialScope,
        _: u64,
    ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
        self.0
            .get(&lease.credential_id)
            .cloned()
            .ok_or(orch_secrets::SecretError::Denied)
    }
}

struct StagingBackend(orch_testkit::ScriptedBackend);

#[async_trait::async_trait]
impl orch_runtime::ExecutionBackend for StagingBackend {
    fn kind(&self) -> orch_runtime::BackendKind {
        orch_runtime::BackendKind::Local
    }
    async fn spawn(
        &self,
        spec: orch_runtime::LaunchSpec,
    ) -> Result<Arc<dyn orch_runtime::RunningProcess>, orch_runtime::RuntimeError> {
        orch_runtime::prepare_auth_files(&spec)?;
        self.0.spawn(spec).await
    }
    async fn inspect(
        &self,
        id: &orch_runtime::RuntimeProcessId,
    ) -> Result<orch_runtime::ProcessInspection, orch_runtime::RuntimeError> {
        self.0.inspect(id).await
    }
    async fn destroy(
        &self,
        id: &orch_runtime::RuntimeProcessId,
    ) -> Result<(), orch_runtime::RuntimeError> {
        self.0.destroy(id).await
    }
}

struct VaultBroker {
    vault: gatehouse_vault::Vault,
    machine: String,
    handle: tokio::runtime::Handle,
}

impl orch_secrets::CredentialBroker for VaultBroker {
    fn redeem(
        &self,
        lease: &gatehouse_wire::CredentialLease,
        _: &orch_secrets::SessionCredentialScope,
        _: u64,
    ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
        self.handle
            .block_on(self.vault.redeem(&self.machine, lease))
            .map_err(|_| orch_secrets::SecretError::Denied)
    }
}

#[async_trait::async_trait]
impl orch_secrets::AuthRefresher for VaultBroker {
    async fn refresh_auth(
        &self,
        metadata: &gatehouse_wire::AuthRefreshMetadata,
        auth: &orch_runtime::SecretString,
    ) -> Result<u64, orch_secrets::SecretError> {
        self.vault
            .refresh_native_auth(&self.machine, metadata, auth.clone())
            .await
            .map_err(|error| match error {
                gatehouse_vault::VaultError::Conflict => orch_secrets::SecretError::Conflict,
                gatehouse_vault::VaultError::Invalid(_) => orch_secrets::SecretError::Invalid,
                _ => orch_secrets::SecretError::Denied,
            })
    }
}

struct SpawningStubDriver(orch_testkit::StubDriver);

#[async_trait::async_trait]
impl orch_driver::HarnessDriver for SpawningStubDriver {
    fn kind(&self) -> HarnessKind {
        self.0.kind()
    }
    async fn probe(
        &self,
        backend: Arc<dyn orch_runtime::ExecutionBackend>,
        request: orch_driver::ProbeRequest,
    ) -> Result<orch_driver::ProbeReport, orch_driver::DriverError> {
        self.0.probe(backend, request).await
    }
    async fn launch(
        &self,
        backend: Arc<dyn orch_runtime::ExecutionBackend>,
        context: orch_driver::DriverLaunchContext,
    ) -> Result<Arc<dyn orch_driver::HarnessSession>, orch_driver::DriverError> {
        let spec = context.launch_spec(backend.kind(), "codex")?;
        let _process = backend.spawn(spec).await?;
        self.0.launch(backend, context).await
    }
}

async fn latest_start_assignment(
    server: &mochiba_state::Gatehouse,
) -> (
    Box<gatehouse_wire::StartSessionEnvelope>,
    Vec<gatehouse_wire::CredentialLease>,
) {
    let machine_doc = server
        .store
        .get("machines", "machine")
        .await
        .unwrap()
        .unwrap();
    let seq = machine_doc.value["next_assignment"].as_u64().unwrap();
    let assignment: orch_control::ServerMessage = serde_json::from_value(
        server
            .store
            .get("assignments", &format!("machine-{seq:020}"))
            .await
            .unwrap()
            .unwrap()
            .value,
    )
    .unwrap();
    let orch_control::ServerMessage::Start {
        envelope,
        credentials,
        ..
    } = assignment
    else {
        panic!("expected Start assignment");
    };
    (envelope, credentials)
}

async fn resolve_launch_spec(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    template: &gatehouse_wire::StartSessionEnvelope,
    account: &ProviderAccount,
) -> orch_runtime::LaunchSpec {
    let mut envelope = template.clone();
    envelope.request.session_id = gatehouse_wire::SessionId::new();
    envelope.idempotency_key = gatehouse_wire::CommandId::new();
    server
        .start_with_provider(admin, "machine", envelope.clone(), &account.id)
        .await
        .unwrap();
    let stored = server
        .session(admin, &envelope.request.session_id.to_string())
        .await
        .unwrap();
    let (dispatched, credentials) = latest_start_assignment(server).await;
    let mut redeemed = std::collections::BTreeMap::new();
    for lease in &credentials {
        let value = server
            .vault()
            .unwrap()
            .redeem("machine", lease)
            .await
            .unwrap();
        redeemed.insert(lease.credential_id.clone(), value);
    }
    let scope = orch_secrets::SessionCredentialScope {
        actor_id: dispatched.actor_id,
        session_id: dispatched.request.session_id,
        orchestrator_id: "machine".into(),
        profile_id: dispatched.request.profile_id,
        harness: dispatched.request.harness,
    };
    let secrets = orch_secrets::SessionSecrets::new(scope, credentials).unwrap();
    let context = orch_driver::DriverLaunchContext {
        session_id: dispatched.request.session_id,
        harness: dispatched.request.harness,
        workspace: std::path::PathBuf::from(&dispatched.request.workspace),
        home: std::path::PathBuf::from("/tmp/session-home"),
        execution: dispatched.request.execution,
        options: dispatched.request.options,
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    let mut spec = context
        .launch_spec(orch_runtime::BackendKind::Local, "claude")
        .unwrap();
    secrets
        .apply_to(&MapBroker(redeemed), &mut spec, mochiba_state::now())
        .unwrap();
    let serialized = serde_json::to_string(&stored.value).unwrap();
    assert!(!serialized.contains("bedrock-secret-val"));
    assert!(!serialized.contains("sub-access-token"));
    assert!(!serialized.contains("test-secret"));
    spec
}

async fn setup_claude_subscription_account(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    profile_id: ProfileId,
    owner: CredentialOwner,
    cred_id: &str,
    account_id: &str,
    auth_json: &str,
) -> (ProviderAccount, u64) {
    server
        .put_provider(
            admin,
            None,
            Provider {
                id: "claude-sub".into(),
                label: "Claude Subscription".into(),
                kind: ProviderKind::ClaudeSubscription,
                enabled: true,
                models: vec![],
                endpoint: None,
                endpoints: vec![],
                bedrock: None,
            },
        )
        .await
        .unwrap();
    let cred = server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(admin),
            gatehouse_vault::CredentialMetadata {
                git: None,
                ai: Some(gatehouse_wire::AiCredentialBinding {
                    provider_id: "claude-sub".into(),
                    kind: gatehouse_wire::AiCredentialKind::ClaudeSubscription,
                }),
                id: cred_id.into(),
                label: "Claude Sub".into(),
                owner: owner.clone(),
                is_active: true,
                allowed_profiles: vec![profile_id],
                allowed_harnesses: vec![HarnessKind::Claude],
                allowed_environment_names: vec!["HARNESS_AUTH_FILE".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::HarnessAuthFile,
                    recipient: "claude".into(),
                }],
            },
            orch_runtime::SecretString::new(auth_json),
            None,
        )
        .await
        .unwrap();
    let account = ProviderAccount {
        id: account_id.into(),
        label: "Subscription Claude".into(),
        provider_id: "claude-sub".into(),
        owner,
        enabled: true,
        credential_id: cred_id.into(),
        allowed_profiles: vec![profile_id],
    };
    server
        .put_provider_account(admin, None, account.clone())
        .await
        .unwrap();
    (account, cred.revision)
}

async fn assert_bad_bedrock_configs_rejected(server: &mochiba_state::Gatehouse, admin: &Principal) {
    for bad_config in [
        None,
        Some(gatehouse_wire::BedrockConfig {
            region: "INVALID_REGION".into(),
            endpoint: None,
        }),
    ] {
        assert!(
            server
                .put_provider(
                    admin,
                    None,
                    Provider {
                        id: "bad-bedrock".into(),
                        label: "Bad Bedrock".into(),
                        kind: ProviderKind::Bedrock,
                        enabled: true,
                        models: vec![],
                        endpoint: None,
                        endpoints: vec![],
                        bedrock: bad_config,
                    },
                )
                .await
                .is_err()
        );
    }
}

async fn setup_bedrock_account(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    profile_id: ProfileId,
    aws_json: &str,
) -> (ProviderAccount, u64) {
    assert_bad_bedrock_configs_rejected(server, admin).await;
    server
        .put_provider(
            admin,
            None,
            Provider {
                id: "bedrock-prod".into(),
                label: "Amazon Bedrock".into(),
                kind: ProviderKind::Bedrock,
                enabled: true,
                models: vec![ProviderModel {
                    id: "us.anthropic.claude-sonnet-4-20250514-v1:0".into(),
                    label: "Claude Sonnet 4 Bedrock".into(),
                }],
                endpoint: None,
                endpoints: vec![],
                bedrock: Some(gatehouse_wire::BedrockConfig {
                    region: "us-east-1".into(),
                    endpoint: Some("https://bedrock-runtime.us-east-1.amazonaws.com".into()),
                }),
            },
        )
        .await
        .unwrap();
    let meta = gatehouse_vault::CredentialMetadata {
        git: None,
        ai: Some(gatehouse_wire::AiCredentialBinding {
            provider_id: "bedrock-prod".into(),
            kind: gatehouse_wire::AiCredentialKind::Bedrock,
        }),
        id: "bedrock-key".into(),
        label: "Bedrock AWS Keys".into(),
        owner: CredentialOwner::Server,
        is_active: true,
        allowed_profiles: vec![profile_id],
        allowed_harnesses: vec![HarnessKind::Claude],
        allowed_environment_names: vec!["BEDROCK_CREDENTIALS".into()],
        allowed_deliveries: vec![gatehouse_vault::Delivery {
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "provider".into(),
        }],
    };
    assert!(
        server
            .vault()
            .unwrap()
            .put(
                mochiba_providers::access(admin),
                meta.clone(),
                orch_runtime::SecretString::new(r#"{"access_key_id":"only-one-field"}"#),
                None,
            )
            .await
            .is_err()
    );
    let cred = server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(admin),
            meta,
            orch_runtime::SecretString::new(aws_json),
            None,
        )
        .await
        .unwrap();
    let account = ProviderAccount {
        id: "account-bedrock".into(),
        label: "Bedrock Claude".into(),
        provider_id: "bedrock-prod".into(),
        owner: CredentialOwner::Server,
        enabled: true,
        credential_id: "bedrock-key".into(),
        allowed_profiles: vec![profile_id],
    };
    server
        .put_provider_account(admin, None, account.clone())
        .await
        .unwrap();
    (account, cred.revision)
}

fn env_val(spec: &orch_runtime::LaunchSpec, key: &str) -> Option<(String, bool)> {
    spec.environment
        .iter()
        .find_map(|(k, v)| (k == key).then(|| (v.expose().to_owned(), v.is_secret())))
}

fn assert_isolated_claude_bundles(
    api_spec: &orch_runtime::LaunchSpec,
    sub_spec: &orch_runtime::LaunchSpec,
    bedrock_spec: &orch_runtime::LaunchSpec,
    sub_json: &str,
) {
    assert_eq!(
        env_val(api_spec, "ANTHROPIC_API_KEY"),
        Some(("test-secret".into(), true))
    );
    assert_eq!(api_spec.auth_files.len(), 0);
    assert!(env_val(api_spec, "CLAUDE_CODE_USE_BEDROCK").is_none());

    assert_eq!(sub_spec.auth_files.len(), 1);
    assert_eq!(sub_spec.auth_files[0].content.expose_secret(), sub_json);
    assert!(env_val(sub_spec, "ANTHROPIC_API_KEY").is_none());
    assert!(env_val(sub_spec, "CLAUDE_CODE_USE_BEDROCK").is_none());

    assert_eq!(bedrock_spec.auth_files.len(), 0);
    assert!(env_val(bedrock_spec, "ANTHROPIC_API_KEY").is_none());
    assert!(env_val(bedrock_spec, "BEDROCK_CREDENTIALS").is_none());
    assert_eq!(
        env_val(bedrock_spec, "CLAUDE_CODE_USE_BEDROCK"),
        Some(("1".into(), false))
    );
    assert_eq!(
        env_val(bedrock_spec, "AWS_REGION"),
        Some(("us-east-1".into(), false))
    );
    assert_eq!(
        env_val(bedrock_spec, "ANTHROPIC_BEDROCK_BASE_URL"),
        Some((
            "https://bedrock-runtime.us-east-1.amazonaws.com".into(),
            false
        ))
    );
    assert_eq!(
        env_val(bedrock_spec, "AWS_ACCESS_KEY_ID"),
        Some(("AKIAEXAMPLEKEY123456".into(), true))
    );
    assert_eq!(
        env_val(bedrock_spec, "AWS_SECRET_ACCESS_KEY"),
        Some(("bedrock-secret-val".into(), true))
    );
    assert_eq!(
        env_val(bedrock_spec, "AWS_SESSION_TOKEN"),
        Some(("bedrock-session-tok".into(), true))
    );
    assert!(!format!("{bedrock_spec:?}").contains("bedrock-secret-val"));
}

#[tokio::test]
async fn three_claude_accounts_deliver_isolated_bundles_without_cross_account_leakage() {
    let (_dir, server, admin, api_account) = fixture().await;
    let profile_id = api_account.allowed_profiles[0];
    let sub_json =
        r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"sub-access-token"}}"#;
    let aws_json = r#"{"access_key_id":"AKIAEXAMPLEKEY123456","secret_access_key":"bedrock-secret-val","session_token":"bedrock-session-tok"}"#;
    let (sub_account, _) = setup_claude_subscription_account(
        &server,
        &admin,
        profile_id,
        CredentialOwner::User(admin.actor_id),
        "sub-key",
        "account-sub",
        sub_json,
    )
    .await;
    let (bedrock_account, bedrock_cred_rev) =
        setup_bedrock_account(&server, &admin, profile_id, aws_json).await;

    // Bedrock destination locks once referenced.
    let bedrock_rev = server
        .store
        .get("providers", "bedrock-prod")
        .await
        .unwrap()
        .unwrap()
        .revision;
    assert!(matches!(
        server
            .put_provider(
                &admin,
                Some(bedrock_rev),
                Provider {
                    id: "bedrock-prod".into(),
                    label: "Amazon Bedrock".into(),
                    kind: ProviderKind::Bedrock,
                    enabled: true,
                    models: vec![],
                    endpoint: None,
                    endpoints: vec![],
                    bedrock: Some(gatehouse_wire::BedrockConfig {
                        region: "eu-west-1".into(),
                        endpoint: None,
                    }),
                },
            )
            .await,
        Err(ServerError::Conflict)
    ));

    // Un-granted server Bedrock account is denied; granting allows launch.
    let template = launch_fixture(&server, &admin, &bedrock_account).await;
    assert!(matches!(
        server
            .start_with_provider(&admin, "machine", template.clone(), &bedrock_account.id)
            .await,
        Err(ServerError::Forbidden)
    ));
    server
        .vault()
        .unwrap()
        .grant(
            mochiba_providers::access(&admin),
            "bedrock-key",
            gatehouse_vault::UseGrant {
                subject: CredentialSubject::User(admin.actor_id),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            bedrock_cred_rev,
        )
        .await
        .unwrap();

    let api_spec = resolve_launch_spec(&server, &admin, &template, &api_account).await;
    let sub_spec = resolve_launch_spec(&server, &admin, &template, &sub_account).await;
    let bedrock_spec = resolve_launch_spec(&server, &admin, &template, &bedrock_account).await;
    assert_isolated_claude_bundles(&api_spec, &sub_spec, &bedrock_spec, sub_json);
}

#[tokio::test]
async fn native_auth_refresh_writeback_enforces_ownership_validation_and_optimistic_concurrency() {
    let (_dir, server, admin, base_account) = fixture().await;
    let vault = server.vault().unwrap();
    let profile_id = base_account.allowed_profiles[0];
    let initial = r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"v1-token","refreshToken":"r1"}}"#;
    let refreshed_a = r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"v2-token","refreshToken":"r2"}}"#;
    let refreshed_b = r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"stale-b-token","refreshToken":"rb"}}"#;
    let (account, cred_rev) = setup_claude_subscription_account(
        &server,
        &admin,
        profile_id,
        CredentialOwner::Server,
        "claude-sub-cred",
        "sub-account",
        initial,
    )
    .await;
    let grant_rev = vault
        .grant(
            mochiba_providers::access(&admin),
            "claude-sub-cred",
            gatehouse_vault::UseGrant {
                subject: CredentialSubject::User(admin.actor_id),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            cred_rev,
        )
        .await
        .unwrap()
        .revision;

    let env_a = launch_fixture(&server, &admin, &account).await;
    let session_a = env_a.request.session_id;
    server
        .start_with_provider(&admin, "machine", env_a.clone(), &account.id)
        .await
        .unwrap();
    let mut env_b = env_a.clone();
    env_b.request.session_id = gatehouse_wire::SessionId::new();
    env_b.idempotency_key = gatehouse_wire::CommandId::new();
    let session_b = env_b.request.session_id;
    server
        .start_with_provider(&admin, "machine", env_b, &account.id)
        .await
        .unwrap();

    let meta_a_v2 = assert_refresh_writeback_and_conflict(
        vault,
        session_a,
        session_b,
        refreshed_a,
        refreshed_b,
    )
    .await;
    let record = vault
        .get(mochiba_providers::access(&admin), "claude-sub-cred")
        .await
        .unwrap();
    assert_eq!(
        (record.value_version, record.value_origin),
        (2, gatehouse_vault::ValueOrigin::Refresh),
        "a server refresh is told apart from a client write"
    );

    // A new session receives the refreshed v2 token, and revoking the grant denies future refreshes.
    assert_refreshed_lease_and_grant_revocation(
        &server,
        &admin,
        &account,
        env_a,
        &meta_a_v2,
        refreshed_a,
        grant_rev,
    )
    .await;
}

async fn assert_refresh_writeback_and_conflict(
    vault: &gatehouse_vault::Vault,
    session_a: gatehouse_wire::SessionId,
    session_b: gatehouse_wire::SessionId,
    refreshed_a: &str,
    refreshed_b: &str,
) -> gatehouse_wire::AuthRefreshMetadata {
    let meta_a = gatehouse_wire::AuthRefreshMetadata {
        session_id: session_a,
        credential_id: "claude-sub-cred".into(),
        expected_version: 1,
        harness: HarnessKind::Claude,
    };
    assert!(matches!(
        vault
            .refresh_native_auth(
                "wrong-machine",
                &meta_a,
                orch_runtime::SecretString::new(refreshed_a)
            )
            .await,
        Err(gatehouse_vault::VaultError::Denied)
    ));
    assert!(matches!(
        vault
            .refresh_native_auth(
                "machine",
                &meta_a,
                orch_runtime::SecretString::new(
                    r#"{"claudeAiOauth":{"accessToken":"x","scopes":[]}}"#
                ),
            )
            .await,
        Err(gatehouse_vault::VaultError::Invalid(_))
    ));
    assert_eq!(
        vault
            .refresh_native_auth(
                "machine",
                &meta_a,
                orch_runtime::SecretString::new(refreshed_a)
            )
            .await
            .unwrap(),
        2
    );
    let meta_a_v2 = gatehouse_wire::AuthRefreshMetadata {
        expected_version: 2,
        ..meta_a
    };
    assert_eq!(
        vault
            .refresh_native_auth(
                "machine",
                &meta_a_v2,
                orch_runtime::SecretString::new(refreshed_a)
            )
            .await
            .unwrap(),
        2
    );
    let meta_b = gatehouse_wire::AuthRefreshMetadata {
        session_id: session_b,
        credential_id: "claude-sub-cred".into(),
        expected_version: 1,
        harness: HarnessKind::Claude,
    };
    assert!(matches!(
        vault
            .refresh_native_auth(
                "machine",
                &meta_b,
                orch_runtime::SecretString::new(refreshed_b)
            )
            .await,
        Err(gatehouse_vault::VaultError::Conflict)
    ));
    meta_a_v2
}

async fn assert_refreshed_lease_and_grant_revocation(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    account: &ProviderAccount,
    mut env_c: gatehouse_wire::StartSessionEnvelope,
    meta_a_v2: &gatehouse_wire::AuthRefreshMetadata,
    refreshed_a: &str,
    grant_rev: u64,
) {
    let vault = server.vault().unwrap();
    env_c.request.session_id = gatehouse_wire::SessionId::new();
    env_c.idempotency_key = gatehouse_wire::CommandId::new();
    server
        .start_with_provider(admin, "machine", env_c, &account.id)
        .await
        .unwrap();
    let (_, leases) = latest_start_assignment(server).await;
    assert_eq!(leases[0].version, 2);
    assert_eq!(
        vault
            .redeem("machine", &leases[0])
            .await
            .unwrap()
            .expose_secret(),
        refreshed_a
    );

    let latest_rev = vault
        .get(mochiba_providers::access(admin), "claude-sub-cred")
        .await
        .unwrap()
        .revision;
    assert!(latest_rev > grant_rev);
    vault
        .grant(
            mochiba_providers::access(admin),
            "claude-sub-cred",
            gatehouse_vault::UseGrant {
                subject: CredentialSubject::User(admin.actor_id),
                is_active: false,
                expires_at_unix_seconds: None,
            },
            latest_rev,
        )
        .await
        .unwrap();
    let v3 =
        r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"v3","refreshToken":"r3"}}"#;
    assert!(matches!(
        vault
            .refresh_native_auth("machine", meta_a_v2, orch_runtime::SecretString::new(v3))
            .await,
        Err(gatehouse_vault::VaultError::Denied)
    ));
}

async fn setup_codex_refresh_fixture(
    server: &mochiba_state::Gatehouse,
    admin: &Principal,
    profile_id: ProfileId,
    workspace_root: &std::path::Path,
    initial_codex: &str,
) -> (ProviderAccount, mochiba_state::Profile) {
    let (prof_doc, mut profile): (_, mochiba_state::Profile) = server
        .document("profiles", &profile_id.to_string())
        .await
        .unwrap();
    profile.harnesses.insert(HarnessKind::Codex);
    profile
        .allowed_actions
        .insert(gatehouse_wire::SessionAction::Observe);
    profile
        .allowed_actions
        .insert(gatehouse_wire::SessionAction::Terminate);
    profile.workspace_roots = vec![workspace_root.to_string_lossy().into_owned()];
    server
        .put_profile(admin, Some(prof_doc.revision), profile.clone())
        .await
        .unwrap();
    server
        .put_provider(
            admin,
            None,
            Provider {
                id: "codex-sub".into(),
                label: "Codex Subscription".into(),
                kind: ProviderKind::CodexSubscription,
                enabled: true,
                models: vec![],
                endpoint: None,
                endpoints: vec![],
                bedrock: None,
            },
        )
        .await
        .unwrap();
    server
        .vault()
        .unwrap()
        .put(
            mochiba_providers::access(admin),
            gatehouse_vault::CredentialMetadata {
                git: None,
                ai: Some(gatehouse_wire::AiCredentialBinding {
                    provider_id: "codex-sub".into(),
                    kind: gatehouse_wire::AiCredentialKind::CodexSubscription,
                }),
                id: "codex-sub-cred".into(),
                label: "Personal Codex Sub".into(),
                owner: CredentialOwner::User(admin.actor_id),
                is_active: true,
                allowed_profiles: vec![profile_id],
                allowed_harnesses: vec![HarnessKind::Codex],
                allowed_environment_names: vec!["HARNESS_AUTH_FILE".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::HarnessAuthFile,
                    recipient: "codex".into(),
                }],
            },
            orch_runtime::SecretString::new(initial_codex),
            None,
        )
        .await
        .unwrap();
    let account = ProviderAccount {
        id: "codex-account".into(),
        label: "Codex Sub".into(),
        provider_id: "codex-sub".into(),
        owner: CredentialOwner::User(admin.actor_id),
        enabled: true,
        credential_id: "codex-sub-cred".into(),
        allowed_profiles: vec![profile_id],
    };
    server
        .put_provider_account(admin, None, account.clone())
        .await
        .unwrap();
    (account, profile)
}

fn build_codex_staging_manager(
    workspace_root: &std::path::Path,
    homes: &std::path::Path,
    profile: &mochiba_state::Profile,
) -> orch_core::SessionManager {
    let policy = orch_core::PolicyBuilder::new(vec![workspace_root.to_path_buf()])
        .unwrap()
        .allowed_harnesses([HarnessKind::Codex])
        .allowed_profiles([profile.id])
        .allowed_backends([orch_runtime::BackendKind::Local])
        .allowed_actions(profile.allowed_actions.clone())
        .allowed_approval_policies([gatehouse_wire::ApprovalPolicy::Untrusted])
        .daemon_identity(true)
        .build()
        .unwrap();
    let mut drivers = orch_driver::DriverRegistry::new();
    drivers
        .register(Arc::new(SpawningStubDriver(orch_testkit::StubDriver::new(
            HarnessKind::Codex,
        ))))
        .unwrap();
    let mut backends = orch_core::BackendRegistry::new();
    backends
        .register(Arc::new(StagingBackend(
            orch_testkit::ScriptedBackend::new(
                orch_runtime::BackendKind::Local,
                [orch_testkit::ProcessScript::stdout_lines(
                    Vec::<String>::new(),
                )],
            ),
        )))
        .unwrap();
    orch_core::SessionManager::new(policy, drivers, backends, homes).unwrap()
}

#[tokio::test]
async fn session_manager_flushes_refreshed_codex_auth_on_exit_before_home_cleanup() {
    let (_dir, server, admin, base_account) = fixture().await;
    let vault = server.vault().unwrap();
    let profile_id = base_account.allowed_profiles[0];
    let workspace_root = tempfile::tempdir().unwrap();
    let workspace_project = workspace_root.path().join("project");
    std::fs::create_dir_all(&workspace_project).unwrap();
    let initial =
        r#"{"auth_mode":"chatgpt","tokens":{"access_token":"codex-v1","refresh_token":"cr1"}}"#;
    let refreshed =
        r#"{"auth_mode":"chatgpt","tokens":{"access_token":"codex-v2","refresh_token":"cr2"}}"#;
    let (account, profile) =
        setup_codex_refresh_fixture(&server, &admin, profile_id, workspace_root.path(), initial)
            .await;

    let mut env = launch_fixture(&server, &admin, &account).await;
    env.request.harness = HarnessKind::Codex;
    env.request.workspace = workspace_project.to_string_lossy().into_owned();
    env.request.allowed_actions = profile.allowed_actions.clone();
    server
        .start_with_provider(&admin, "machine", env, &account.id)
        .await
        .unwrap();
    let (envelope, credentials) = latest_start_assignment(&server).await;

    let homes = tempfile::tempdir().unwrap();
    let manager = build_codex_staging_manager(workspace_root.path(), homes.path(), &profile);

    let scope = orch_secrets::SessionCredentialScope {
        actor_id: envelope.actor_id,
        session_id: envelope.request.session_id,
        orchestrator_id: "machine".into(),
        profile_id,
        harness: HarnessKind::Codex,
    };
    let secrets = orch_secrets::SessionSecrets::new(scope, credentials).unwrap();
    let broker = Arc::new(VaultBroker {
        vault: vault.clone(),
        machine: "machine".into(),
        handle: tokio::runtime::Handle::current(),
    });
    let session_id = envelope.request.session_id;
    manager
        .start_with_services(
            *envelope,
            orch_core::SessionServices {
                credentials: Some(orch_core::SessionCredentials {
                    broker: broker.clone(),
                    refresher: Some(broker),
                    secrets,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    assert!(
        !manager
            .sync_session_auth(admin.actor_id, session_id)
            .await
            .unwrap()
    );
    let staged_file = homes
        .path()
        .join(session_id.to_string())
        .join(".codex/auth.json");
    assert_eq!(std::fs::read_to_string(&staged_file).unwrap(), initial);
    std::fs::write(&staged_file, refreshed).unwrap();
    manager
        .send_command(gatehouse_wire::CommandEnvelope {
            command_id: gatehouse_wire::CommandId::new(),
            session_id,
            actor_id: admin.actor_id,
            command: gatehouse_wire::HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    assert!(!staged_file.exists());
    let updated = vault
        .get(mochiba_providers::access(&admin), "codex-sub-cred")
        .await
        .unwrap();
    assert_eq!(updated.version, 2);
}

#[tokio::test]
async fn refreshes_leave_the_api_value_version_and_an_api_write_moves_it() {
    let (_dir, server, admin, base_account) = fixture().await;
    let vault = server.vault().unwrap();
    let access = mochiba_providers::access(&admin);
    let oauth = |token: &str| {
        format!(
            r#"{{"claudeAiOauth":{{"scopes":["user:inference"],"accessToken":"{token}","refreshToken":"r"}}}}"#
        )
    };
    let (account, revision) = setup_claude_subscription_account(
        &server,
        &admin,
        base_account.allowed_profiles[0],
        CredentialOwner::Server,
        "claude-sub-cred",
        "sub-account",
        &oauth("v1"),
    )
    .await;
    let grant = gatehouse_vault::UseGrant {
        subject: CredentialSubject::User(admin.actor_id),
        is_active: true,
        expires_at_unix_seconds: None,
    };
    vault
        .grant(access, "claude-sub-cred", grant, revision)
        .await
        .unwrap();
    let envelope = launch_fixture(&server, &admin, &account).await;
    let session_id = envelope.request.session_id;
    server
        .start_with_provider(&admin, "machine", envelope, &account.id)
        .await
        .unwrap();

    for (expected_version, token) in [(1, "v2"), (2, "v3")] {
        let metadata = gatehouse_wire::AuthRefreshMetadata {
            session_id,
            credential_id: "claude-sub-cred".into(),
            expected_version,
            harness: HarnessKind::Claude,
        };
        let secret = orch_runtime::SecretString::new(oauth(token));
        vault
            .refresh_native_auth("machine", &metadata, secret)
            .await
            .unwrap();
    }
    let record = vault.get(access, "claude-sub-cred").await.unwrap();
    let identity = (
        record.value_version,
        record.value_origin,
        record.api_value_version,
    );
    assert_eq!(identity, (3, gatehouse_vault::ValueOrigin::Refresh, 1));

    let secret = orch_runtime::SecretString::new(oauth("v4"));
    let record = vault
        .put(access, record.metadata, secret, Some(record.revision))
        .await
        .unwrap();
    let identity = (
        record.value_version,
        record.value_origin,
        record.api_value_version,
    );
    assert_eq!(identity, (4, gatehouse_vault::ValueOrigin::Api, 4));
}
