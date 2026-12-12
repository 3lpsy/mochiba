use gatehouse_wire::{CredentialOwner, CredentialPurpose, HarnessKind, ProfileSecretBinding};
use mochiba_providers::ProviderAccount;
use mochiba_providers::ProviderService;
use mochiba_sessions::{SessionDuplicate, SessionPolicy};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError};

#[tokio::test]
async fn duplicate_is_independent_and_preserves_encrypted_secret_scope() {
    let (_dir, server, admin) = vault_fixture().await;
    let mut profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let access = gatehouse_vault::Access {
        actor_id: admin.actor_id,
        is_admin: true,
    };
    let secret = server
        .vault()
        .unwrap()
        .put(
            access,
            deployment_secret(admin.actor_id, profile.id),
            orch_runtime::SecretString::new("synthetic-copy-secret"),
            None,
        )
        .await
        .unwrap();
    profile.secret_bindings.push(ProfileSecretBinding {
        credential_id: "copy-secret".into(),
        environment_name: "DEPLOY_TOKEN".into(),
        harnesses: [HarnessKind::Claude].into(),
        delivery: gatehouse_wire::CredentialDeliveryMode::default(),
        credential_slot: None,
    });
    let old = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    server
        .put_profile(&admin, Some(old.revision), profile.clone())
        .await
        .unwrap();
    let before = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    let copied = server
        .duplicate_profile(&admin, profile.id, before.revision, " Review copy ".into())
        .await
        .unwrap();
    let (_, actual): (_, Profile) = server
        .document("profiles", &copied.to_string())
        .await
        .unwrap();
    let mut expected = profile.clone();
    expected.id = copied;
    expected.name = "Review copy".into();
    assert_eq!(
        serde_json::to_value(actual).unwrap(),
        serde_json::to_value(expected).unwrap()
    );
    assert_eq!(
        server
            .store
            .get("profiles", &profile.id.to_string())
            .await
            .unwrap()
            .unwrap(),
        before
    );
    let updated = server
        .vault()
        .unwrap()
        .get(access, "copy-secret")
        .await
        .unwrap();
    assert_eq!(updated.version, secret.version);
    assert_eq!(updated.metadata.allowed_profiles, vec![profile.id, copied]);
    let stored = server
        .store
        .get("credentials", "copy-secret")
        .await
        .unwrap()
        .unwrap();
    assert!(!stored.value.to_string().contains("synthetic-copy-secret"));
    assert!(
        server
            .duplicate_profile(&admin, profile.id, before.revision + 1, "Stale copy".into())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn duplicate_requires_admin_and_valid_name_without_partial_creation() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let source = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut user = admin.clone();
    user.is_admin = false;
    assert!(matches!(
        server
            .duplicate_profile(&user, profile.id, source.revision, "Copy".into())
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(matches!(
        server
            .duplicate_profile(&admin, profile.id, source.revision, " \n ".into())
            .await,
        Err(ServerError::Invalid)
    ));
    assert_eq!(
        server
            .store
            .list_page("profiles", None, 100)
            .await
            .unwrap()
            .documents
            .len(),
        1
    );
}

#[tokio::test]
async fn duplicate_expands_managed_account_and_ai_credential_scopes_together() {
    let (_dir, server, admin) = vault_fixture().await;
    let profile = mochiba_testkit::profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let provider = mochiba_providers::Provider {
        id: "copy-provider".into(),
        label: "API provider".into(),
        kind: mochiba_providers::ProviderKind::AnthropicApi,
        enabled: true,
        models: vec![],
        endpoint: None,
        bedrock: None,
        endpoints: vec![],
    };
    server.put_provider(&admin, None, provider).await.unwrap();
    let access = gatehouse_vault::Access {
        actor_id: admin.actor_id,
        is_admin: true,
    };
    server
        .vault()
        .unwrap()
        .put(
            access,
            gatehouse_vault::CredentialMetadata {
                git: None,
                id: "copy-api".into(),
                label: "API key".into(),
                owner: CredentialOwner::User(admin.actor_id),
                is_active: true,
                ai: Some(gatehouse_wire::AiCredentialBinding {
                    provider_id: "copy-provider".into(),
                    kind: gatehouse_wire::AiCredentialKind::ApiKey,
                }),
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![HarnessKind::Claude],
                allowed_environment_names: vec!["ANTHROPIC_API_KEY".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::HarnessEnvironment,
                    recipient: "provider".into(),
                }],
            },
            orch_runtime::SecretString::new("synthetic-api-key"),
            None,
        )
        .await
        .unwrap();
    let account = ProviderAccount {
        id: "copy-account".into(),
        label: "Development API".into(),
        provider_id: "copy-provider".into(),
        owner: CredentialOwner::User(admin.actor_id),
        enabled: true,
        credential_id: "copy-api".into(),
        allowed_profiles: vec![profile.id],
    };
    server
        .put_provider_account(&admin, None, account)
        .await
        .unwrap();
    let source = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    let target = server
        .duplicate_profile(
            &admin,
            profile.id,
            source.revision,
            "Another profile".into(),
        )
        .await
        .unwrap();
    let (_, account): (_, ProviderAccount) = server
        .document("provider_accounts", "copy-account")
        .await
        .unwrap();
    assert_eq!(account.allowed_profiles, vec![profile.id, target]);
    let credential = server
        .vault()
        .unwrap()
        .get(access, "copy-api")
        .await
        .unwrap();
    assert_eq!(
        credential.metadata.allowed_profiles,
        vec![profile.id, target]
    );
}

async fn vault_fixture() -> (tempfile::TempDir, Gatehouse, Principal) {
    let (dir, server, admin, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = gatehouse_vault::Vault::open(server.store.clone(), &dir.path().join("vault.key"))
        .await
        .unwrap();
    let server = server.with_vault(std::sync::Arc::new(vault));
    (dir, server, admin)
}

fn deployment_secret(
    owner: gatehouse_wire::ActorId,
    profile: gatehouse_wire::ProfileId,
) -> gatehouse_vault::CredentialMetadata {
    gatehouse_vault::CredentialMetadata {
        git: None,
        id: "copy-secret".into(),
        label: "Deployment".into(),
        ai: None,
        owner: CredentialOwner::User(owner),
        is_active: true,
        allowed_profiles: vec![profile],
        allowed_harnesses: vec![HarnessKind::Claude],
        allowed_environment_names: vec!["DEPLOY_TOKEN".into()],
        allowed_deliveries: vec![gatehouse_vault::Delivery {
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "harness".into(),
        }],
    }
}
