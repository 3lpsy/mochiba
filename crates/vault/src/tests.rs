use crate::*;
use gatehouse_store::{Change, Store};
use gatehouse_wire::{
    ActorId, CommandId, CredentialOwner, CredentialPurpose, CredentialSubject, ExecutionTarget,
    HarnessKind, HarnessOptions, ProfileId, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest,
};
use orch_runtime::SecretString;
use std::collections::BTreeSet;

struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    vault: Vault,
    admin: Access,
    user: Access,
    profile: ProfileId,
    session: SessionId,
}

impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
                .unwrap();
        }
        let store = Store::connect("sqlite::memory:").await.unwrap();
        let admin = Access {
            actor_id: ActorId::new(),
            is_admin: true,
        };
        let user = Access {
            actor_id: ActorId::new(),
            is_admin: false,
        };
        let profile = ProfileId::new();
        let session = SessionId::new();
        let start = StartSessionEnvelope {
            actor_id: user.actor_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: session,
                owner_id: user.actor_id,
                profile_id: profile,
                harness: HarnessKind::Codex,
                workspace: "/workspace/project".into(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options: HarnessOptions::default(),
                assets: vec![],
                allowed_actions: BTreeSet::from([gatehouse_wire::SessionAction::Start]),
            },
        };
        let now = crate::state::now().unwrap();
        store.apply(vec![
            Change { kind: "users".into(), id: admin.actor_id.to_string(), expected_revision: None,
                value: Some(serde_json::json!({"enabled":true,"principal":{"actor_id":admin.actor_id,"is_admin":true,"profiles":[profile]}})) },
            Change { kind: "users".into(), id: user.actor_id.to_string(), expected_revision: None,
                value: Some(serde_json::json!({"enabled":true,"principal":{"actor_id":user.actor_id,"is_admin":false,"profiles":[profile],"targets":["local"]}})) },
            Change { kind: "profiles".into(), id: profile.to_string(), expected_revision: None,
                value: Some(serde_json::json!({"id":profile,"enabled":true,"execution":{"type":"local","identity":{"type":"daemon"}},"harnesses":["codex"],"workspace_roots":["/workspace"]})) },
            Change { kind: "machines".into(), id: "machine-1".into(), expected_revision: None,
                value: Some(serde_json::json!({"id":"machine-1","profile_id":profile,"expires_at":now+3600,"is_revoked":false})) },
            Change { kind: "sessions".into(), id: session.to_string(), expected_revision: None,
                value: Some(serde_json::json!({"id":session,"owner_id":user.actor_id,"machine_id":"machine-1","start":start,"status":"running"})) },
        ]).await.unwrap();
        let vault = Vault::open(store.clone(), &directory.path().join("master.key"))
            .await
            .unwrap();
        Self {
            directory,
            store,
            vault,
            admin,
            user,
            profile,
            session,
        }
    }
    fn metadata(&self, owner: CredentialOwner) -> CredentialMetadata {
        CredentialMetadata {
            git: None,
            ai: None,
            id: "provider-key".into(),
            label: "Provider key".into(),
            owner,
            is_active: true,
            allowed_profiles: vec![self.profile],
            allowed_harnesses: vec![HarnessKind::Codex],
            allowed_environment_names: vec!["API_KEY".into()],
            allowed_deliveries: vec![Delivery {
                purpose: CredentialPurpose::HarnessEnvironment,
                recipient: "provider.example".into(),
            }],
        }
    }
    fn request(&self) -> LeaseRequest {
        LeaseRequest {
            credential_id: "provider-key".into(),
            session_id: self.session,
            environment_name: "API_KEY".into(),
            purpose: CredentialPurpose::HarnessEnvironment,
            recipient: "provider.example".into(),
            ttl_seconds: 300,
        }
    }
}

#[tokio::test]
async fn encrypted_credentials_survive_restart_without_plaintext_or_admin_personal_access() {
    let fixture = Fixture::new().await;
    fixture
        .vault
        .put(
            fixture.user,
            fixture.metadata(CredentialOwner::User(fixture.user.actor_id)),
            SecretString::new("private-fixture-token"),
            None,
        )
        .await
        .unwrap();
    let stored = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    assert!(
        !serde_json::to_string(&stored)
            .unwrap()
            .contains("private-fixture-token")
    );
    assert!(
        fixture
            .vault
            .get(fixture.admin, "provider-key")
            .await
            .is_err()
    );
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let reopened = Vault::open(
        fixture.store.clone(),
        &fixture.directory.path().join("master.key"),
    )
    .await
    .unwrap();
    let secret = reopened.redeem("machine-1", &lease).await.unwrap();
    assert_eq!(secret.expose_secret(), "private-fixture-token");
    assert!(!format!("{secret:?}").contains("private-fixture-token"));
    assert!(reopened.redeem("machine-2", &lease).await.is_err());
    let mut forged = lease.clone();
    forged.recipient = "other.example".into();
    assert!(reopened.redeem("machine-1", &forged).await.is_err());
}

#[tokio::test]
async fn current_team_membership_and_grants_control_every_redemption() {
    let fixture = Fixture::new().await;
    let credential = fixture
        .vault
        .put(
            fixture.admin,
            fixture.metadata(CredentialOwner::Server),
            SecretString::new("shared-fixture-token"),
            None,
        )
        .await
        .unwrap();
    assert!(
        fixture
            .vault
            .lease(fixture.user, fixture.request())
            .await
            .is_err()
    );
    let team = fixture
        .vault
        .create_team(
            fixture.admin,
            Team {
                id: "engineering".into(),
                name: "Engineering".into(),
                members: BTreeSet::from([fixture.user.actor_id]),
                is_active: true,
            },
        )
        .await
        .unwrap();
    fixture
        .vault
        .grant(
            fixture.admin,
            "provider-key",
            UseGrant {
                subject: CredentialSubject::Team(team.team.id.clone()),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            credential.revision,
        )
        .await
        .unwrap();
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .vault
            .redeem("machine-1", &lease)
            .await
            .unwrap()
            .expose_secret(),
        "shared-fixture-token"
    );
    fixture
        .vault
        .set_members(fixture.admin, &team.team.id, BTreeSet::new(), team.revision)
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_err());
    assert!(
        fixture
            .vault
            .set_members(
                fixture.user,
                &team.team.id,
                BTreeSet::from([fixture.user.actor_id]),
                team.revision
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn rotation_revocation_and_live_machine_state_reject_old_leases() {
    let fixture = Fixture::new().await;
    let metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    let first = fixture
        .vault
        .put(
            fixture.user,
            metadata.clone(),
            SecretString::new("first-token"),
            None,
        )
        .await
        .unwrap();
    let old = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let rotated = fixture
        .vault
        .put(
            fixture.user,
            metadata,
            SecretString::new("second-token"),
            Some(first.revision),
        )
        .await
        .unwrap();
    assert_eq!(rotated.version, 2);
    assert!(fixture.vault.redeem("machine-1", &old).await.is_err());
    let current = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    fixture
        .vault
        .revoke_lease(fixture.user, &current)
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &current).await.is_err());
    let mut request = fixture.request();
    request.ttl_seconds = 299;
    let next = fixture.vault.lease(fixture.user, request).await.unwrap();
    let machine = fixture
        .store
        .get("machines", "machine-1")
        .await
        .unwrap()
        .unwrap();
    let mut value = machine.value;
    value["is_revoked"] = true.into();
    fixture
        .store
        .apply(vec![Change {
            kind: "machines".into(),
            id: machine.id,
            expected_revision: Some(machine.revision),
            value: Some(value),
        }])
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &next).await.is_err());
}

#[tokio::test]
async fn ciphertext_policy_tampering_and_unsafe_keys_fail_closed() {
    let fixture = Fixture::new().await;
    fixture
        .vault
        .put(
            fixture.user,
            fixture.metadata(CredentialOwner::User(fixture.user.actor_id)),
            SecretString::new("tamper-fixture-token"),
            None,
        )
        .await
        .unwrap();
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let stored = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    let mut tampered = stored.value;
    tampered["policy"]["metadata"]["label"] = "altered".into();
    fixture
        .store
        .apply(vec![Change {
            kind: "credentials".into(),
            id: stored.id,
            expected_revision: Some(stored.revision),
            value: Some(tampered),
        }])
        .await
        .unwrap();
    assert!(matches!(
        fixture.vault.redeem("machine-1", &lease).await,
        Err(VaultError::Encryption)
    ));
    let key = fixture.directory.path().join("master.key");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
        let Err(VaultError::KeyFile(refusal)) = Vault::open(fixture.store.clone(), &key).await
        else {
            panic!("a group-readable key file was accepted");
        };
        assert_eq!(refusal.path, key);
        assert_eq!(
            refusal.check,
            mochiba_private_files::FileCheck::Mode {
                mode: 0o644,
                offending: 0o044
            }
        );
    }
}

#[tokio::test]
async fn preparing_session_can_lease_but_cannot_redeem_before_dispatch() {
    let fixture = Fixture::new().await;
    let credential = fixture
        .vault
        .put(
            fixture.user,
            fixture.metadata(CredentialOwner::User(fixture.user.actor_id)),
            SecretString::new("dispatch-fixture-token"),
            None,
        )
        .await
        .unwrap();
    let original = fixture
        .store
        .get("sessions", &fixture.session.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut preparing = original.value;
    preparing["status"] = "preparing".into();
    fixture
        .store
        .apply(vec![Change {
            kind: "sessions".into(),
            id: original.id.clone(),
            expected_revision: Some(original.revision),
            value: Some(preparing),
        }])
        .await
        .unwrap();
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_err());
    let current = fixture
        .store
        .get("sessions", &original.id)
        .await
        .unwrap()
        .unwrap();
    let mut pending = current.value;
    pending["status"] = "pending".into();
    fixture
        .store
        .apply(vec![Change {
            kind: "sessions".into(),
            id: original.id,
            expected_revision: Some(current.revision),
            value: Some(pending),
        }])
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_ok());
    fixture
        .vault
        .set_active(fixture.user, "provider-key", false, credential.revision)
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_err());
    let mut too_long = fixture.request();
    too_long.ttl_seconds = 301;
    assert!(fixture.vault.lease(fixture.user, too_long).await.is_err());
}

#[tokio::test]
async fn team_updates_and_grant_inspection_require_management_access() {
    let fixture = Fixture::new().await;
    let credential = fixture
        .vault
        .put(
            fixture.admin,
            fixture.metadata(CredentialOwner::Server),
            SecretString::new("private-team-test"),
            None,
        )
        .await
        .unwrap();
    let team = fixture
        .vault
        .create_team(
            fixture.admin,
            Team {
                id: "edit-team".into(),
                name: "Original".into(),
                members: [fixture.user.actor_id].into(),
                is_active: true,
            },
        )
        .await
        .unwrap();
    fixture
        .vault
        .grant(
            fixture.admin,
            "provider-key",
            UseGrant {
                subject: CredentialSubject::Team(team.team.id.clone()),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            credential.revision,
        )
        .await
        .unwrap();
    assert_eq!(
        fixture
            .vault
            .grants(fixture.admin, "provider-key")
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(matches!(
        fixture.vault.grants(fixture.user, "provider-key").await,
        Err(VaultError::Denied)
    ));
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let changed = Team {
        name: "Renamed".into(),
        is_active: false,
        ..team.team
    };
    assert!(matches!(
        fixture
            .vault
            .update_team(fixture.user, changed.clone(), team.revision)
            .await,
        Err(VaultError::Denied)
    ));
    let saved = fixture
        .vault
        .update_team(fixture.admin, changed.clone(), team.revision)
        .await
        .unwrap();
    assert_eq!(saved.team.name, "Renamed");
    assert!(matches!(
        fixture
            .vault
            .update_team(fixture.admin, changed, team.revision)
            .await,
        Err(VaultError::Conflict)
    ));
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_err());
    assert!(
        fixture
            .vault
            .lease(fixture.user, fixture.request())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn legacy_policy_serialization_remains_unchanged_when_ai_binding_is_absent() {
    let fixture = Fixture::new().await;
    let metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    assert!(metadata.ai.is_none());
    let serialized = serde_json::to_value(&metadata).unwrap();
    assert!(serialized.get("ai").is_none());
    let record = fixture
        .vault
        .put(
            fixture.user,
            metadata,
            SecretString::new("legacy-value"),
            None,
        )
        .await
        .unwrap();
    let (_, stored) = fixture.vault.load(&record.metadata.id).await.unwrap();
    let old_policy = serde_json::to_value(stored.policy()).unwrap();
    assert!(old_policy["metadata"].get("ai").is_none());
    let decoded: crate::model::SecretPolicy = serde_json::from_value(old_policy).unwrap();
    assert!(decoded.metadata.ai.is_none());
    assert_eq!(
        fixture.vault.decrypt(&stored).unwrap().expose_secret(),
        "legacy-value"
    );
}

#[tokio::test]
async fn metadata_only_edits_preserve_values_revoke_old_leases_and_enforce_ownership() {
    let fixture = Fixture::new().await;
    let record = fixture
        .vault
        .put(
            fixture.user,
            fixture.metadata(CredentialOwner::User(fixture.user.actor_id)),
            SecretString::new("unchanged-private-value"),
            None,
        )
        .await
        .unwrap();
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let mut metadata = record.metadata.clone();
    metadata.label = "Shared deployment token".into();
    metadata.allowed_harnesses.push(HarnessKind::Claude);
    assert!(
        fixture
            .vault
            .update_metadata(fixture.admin, metadata.clone(), record.revision)
            .await
            .is_err()
    );
    let updated = fixture
        .vault
        .update_metadata(fixture.user, metadata.clone(), record.revision)
        .await
        .unwrap();
    assert!(updated.version > record.version);
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_err());
    let next = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .vault
            .redeem("machine-1", &next)
            .await
            .unwrap()
            .expose_secret(),
        "unchanged-private-value"
    );
    assert!(matches!(
        fixture
            .vault
            .update_metadata(fixture.user, metadata, record.revision)
            .await,
        Err(VaultError::Conflict)
    ));
}

#[tokio::test]
async fn git_credentials_bind_repository_profiles_and_service_use() {
    let f = Fixture::new().await;
    let repository = "https://example.com/team/project.git";
    let mut metadata = f.metadata(CredentialOwner::User(f.user.actor_id));
    assert!(
        !serde_json::to_string(&metadata)
            .unwrap()
            .contains("\"git\"")
    );
    metadata.git = Some(gatehouse_wire::GitCredentialBinding {
        repository: repository.into(),
        kind: gatehouse_wire::GitCredentialKind::HttpsToken,
    });
    metadata.allowed_harnesses.clear();
    metadata.allowed_environment_names = vec!["GIT_AUTH".into()];
    metadata.allowed_deliveries = vec![Delivery {
        purpose: CredentialPurpose::AssetFetch,
        recipient: gatehouse_wire::git_credential_recipient(repository).unwrap(),
    }];
    let value = r#"{"kind":"https_token","username":"git","token":"synthetic-token"}"#;
    let saved = f
        .vault
        .put(f.user, metadata.clone(), SecretString::new(value), None)
        .await
        .unwrap();
    assert_eq!(
        f.vault
            .resolve_git(f.user, &metadata.id, repository, f.profile)
            .await
            .unwrap()
            .expose_secret(),
        value
    );
    assert!(
        f.vault
            .resolve_git(f.admin, &metadata.id, repository, f.profile)
            .await
            .is_err()
    );
    assert!(
        f.vault
            .resolve_git(
                f.user,
                &metadata.id,
                "https://example.com/team/other.git",
                f.profile
            )
            .await
            .is_err()
    );
    assert!(
        f.vault
            .resolve_git(f.user, &metadata.id, repository, ProfileId::new())
            .await
            .is_err()
    );
    let mut invalid = metadata.clone();
    invalid.allowed_harnesses.push(HarnessKind::Claude);
    assert!(invalid.ensure_valid().is_err());
    invalid = metadata.clone();
    invalid.allowed_deliveries[0].recipient = "git:other".into();
    assert!(invalid.ensure_valid().is_err());
    assert!(
        f.vault
            .put(
                f.user,
                metadata.clone(),
                SecretString::new("plain-token"),
                Some(saved.revision)
            )
            .await
            .is_err()
    );
    assert_git_requires_current_service_access(&f, &metadata.id, repository).await;
    f.vault
        .set_active(f.user, &metadata.id, false, saved.revision)
        .await
        .unwrap();
    assert!(
        f.vault
            .resolve_git(f.user, &metadata.id, repository, f.profile)
            .await
            .is_err()
    );
}

async fn assert_git_requires_current_service_access(
    f: &Fixture,
    credential_id: &str,
    repository: &str,
) {
    let actor = f
        .store
        .get("users", &f.user.actor_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut data = actor.value.clone();
    data["principal"]["targets"] = serde_json::json!([]);
    f.store
        .apply(vec![Change {
            kind: "users".into(),
            id: f.user.actor_id.to_string(),
            expected_revision: Some(actor.revision),
            value: Some(data),
        }])
        .await
        .unwrap();
    assert!(
        f.vault
            .resolve_git(f.user, credential_id, repository, f.profile)
            .await
            .is_err()
    );
    f.store
        .apply(vec![Change {
            kind: "users".into(),
            id: f.user.actor_id.to_string(),
            expected_revision: Some(actor.revision + 1),
            value: Some(actor.value),
        }])
        .await
        .unwrap();
}

#[tokio::test]
async fn external_source_is_admin_bound_and_rechecked_on_each_redemption() {
    use std::os::unix::fs::PermissionsExt;
    let mut fixture = Fixture::new().await;
    let root = fixture.directory.path();
    let key = root.join("provider-token");
    let executable = root.join("op");
    let config = root.join("providers.toml");
    std::fs::write(&executable, "#!/bin/sh\n[ \"$1 $2 $3\" = 'read --no-newline op://vault/item/field' ] || exit 1\nprintf '%s' \"$OP_SERVICE_ACCOUNT_TOKEN\"").unwrap();
    std::fs::set_permissions(&executable, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(&key, "first").unwrap();
    std::fs::write(&config,format!("[sources.build]\nprovider='one_password'\nreference='op://vault/item/field'\nexecutable='{}'\ntoken_file='{}'",executable.display(),key.display())).unwrap();
    fixture.vault = fixture.vault.with_providers(&config).unwrap();
    assert!(fixture.vault.available_sources(fixture.user).await.is_err());
    let private = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    assert!(
        fixture
            .vault
            .put_from(
                fixture.user,
                private,
                SecretString::new(""),
                Some("build".into()),
                None
            )
            .await
            .is_err()
    );
    let record = fixture
        .vault
        .put_from(
            fixture.admin,
            fixture.metadata(CredentialOwner::Server),
            SecretString::new(""),
            Some("build".into()),
            None,
        )
        .await
        .unwrap();
    assert!(
        fixture
            .vault
            .lease(fixture.user, fixture.request())
            .await
            .is_err()
    );
    fixture
        .vault
        .grant(
            fixture.admin,
            &record.metadata.id,
            UseGrant {
                subject: CredentialSubject::User(fixture.user.actor_id),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            record.revision,
        )
        .await
        .unwrap();
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .vault
            .redeem("machine-1", &lease)
            .await
            .unwrap()
            .expose_secret(),
        "first"
    );
    std::fs::write(&key, "rotated").unwrap();
    assert_eq!(
        fixture
            .vault
            .redeem("machine-1", &lease)
            .await
            .unwrap()
            .expose_secret(),
        "rotated"
    );
    fixture
        .vault
        .revoke_lease(fixture.user, &lease)
        .await
        .unwrap();
    assert!(fixture.vault.redeem("machine-1", &lease).await.is_err());
}

async fn seed_audit_events(fixture: &Fixture, secret_value: &str) {
    let record = fixture
        .vault
        .put(
            fixture.admin,
            fixture.metadata(CredentialOwner::Server),
            SecretString::new(secret_value),
            None,
        )
        .await
        .unwrap();
    let team = fixture
        .vault
        .create_team(
            fixture.admin,
            Team {
                id: "alpha".into(),
                name: "Alpha".into(),
                members: BTreeSet::from([fixture.user.actor_id]),
                is_active: true,
            },
        )
        .await
        .unwrap();
    let granted = fixture
        .vault
        .grant(
            fixture.admin,
            &record.metadata.id,
            UseGrant {
                subject: CredentialSubject::Team(team.team.id.clone()),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            record.revision,
        )
        .await
        .unwrap();
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let redeemed = fixture.vault.redeem("machine-1", &lease).await.unwrap();
    assert_eq!(redeemed.expose_secret(), secret_value);
    fixture
        .vault
        .grant(
            fixture.admin,
            &record.metadata.id,
            UseGrant {
                subject: CredentialSubject::Team(team.team.id.clone()),
                is_active: false,
                expires_at_unix_seconds: None,
            },
            granted.revision,
        )
        .await
        .unwrap();
    fixture
        .vault
        .record_session_revocation(fixture.admin, fixture.session, "grant_revoked:provider-key")
        .await
        .unwrap();
}

#[tokio::test]
async fn audit_log_records_metadata_only_with_admin_only_pagination_and_trimming() {
    let fixture = Fixture::new().await;
    let secret_value = "ultra-sensitive-vault-secret-998877";
    seed_audit_events(&fixture, secret_value).await;

    // Non-admins are strictly forbidden from reading audit entries.
    assert!(matches!(
        fixture
            .vault
            .list_audit(fixture.user, CredentialAuditQuery::default())
            .await,
        Err(VaultError::Denied)
    ));

    // Paginate newest-first through all recorded entries.
    let mut collected = Vec::new();
    let mut cursor = None;
    loop {
        let page = fixture
            .vault
            .list_audit(
                fixture.admin,
                CredentialAuditQuery {
                    before: cursor,
                    limit: Some(2),
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        collected.extend(page.items);
        if page.next.is_none() {
            break;
        }
        cursor = page.next;
    }
    assert!(collected.len() >= 7);
    assert_eq!(collected[0].action, CredentialAuditAction::SessionRevoked);
    assert_eq!(collected[0].session_id, Some(fixture.session));

    // Verify no secret value ever appears in serialized audit entries or raw store documents.
    assert!(
        !serde_json::to_string(&collected)
            .unwrap()
            .contains(secret_value)
    );
    let raw_docs = fixture.store.list("credential_audit", 100).await.unwrap();
    for doc in &raw_docs {
        assert!(!doc.value.to_string().contains(secret_value));
    }

    // Filter by target kind and actor.
    let lease_page = fixture
        .vault
        .list_audit(
            fixture.admin,
            CredentialAuditQuery {
                target_kind: Some(CredentialAuditTargetKind::Lease),
                actor_user_id: Some(fixture.user.actor_id),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(lease_page.items.len(), 2);
    assert_eq!(
        lease_page.items[0].action,
        CredentialAuditAction::LeaseRedeemed
    );
    assert_eq!(
        lease_page.items[0].grant_id.as_deref(),
        Some("provider-key:team:alpha")
    );
    assert_eq!(
        lease_page.items[1].action,
        CredentialAuditAction::LeaseIssued
    );

    // Bounded retention trims oldest entries.
    let trimmed = fixture.vault.trim_audit_to(3).await.unwrap();
    assert_eq!(trimmed, raw_docs.len() - 3);
    let remaining = fixture
        .vault
        .list_audit(fixture.admin, CredentialAuditQuery::default())
        .await
        .unwrap();
    assert_eq!(remaining.items.len(), 3);
    assert_eq!(
        remaining.items[0].action,
        CredentialAuditAction::SessionRevoked
    );
}

#[tokio::test]
async fn expired_lease_retention_cleanup_reclaims_past_grace_and_keeps_active() {
    let fixture = Fixture::new().await;
    fixture
        .vault
        .put(
            fixture.user,
            fixture.metadata(CredentialOwner::User(fixture.user.actor_id)),
            SecretString::new("cleanup-fixture-secret"),
            None,
        )
        .await
        .unwrap();
    let mut short_req = fixture.request();
    short_req.ttl_seconds = 10;
    let short_lease = fixture.vault.lease(fixture.user, short_req).await.unwrap();
    let mut long_req = fixture.request();
    long_req.ttl_seconds = 300;
    let long_lease = fixture.vault.lease(fixture.user, long_req).await.unwrap();

    // Within grace window: nothing deleted.
    let within_grace = fixture
        .vault
        .sweep_expired_leases_at(
            short_lease.expires_at_unix_seconds + 60,
            EXPIRED_LEASE_GRACE_SECONDS,
            100,
        )
        .await
        .unwrap();
    assert_eq!(within_grace, 0);

    // Past grace for short lease only: deletes short lease, keeps long lease.
    let swept = fixture
        .vault
        .sweep_expired_leases_at(
            short_lease.expires_at_unix_seconds + EXPIRED_LEASE_GRACE_SECONDS,
            EXPIRED_LEASE_GRACE_SECONDS,
            100,
        )
        .await
        .unwrap();
    assert_eq!(swept, 1);
    let stored = fixture.store.list("credential_leases", 100).await.unwrap();
    assert_eq!(stored.len(), 1);
    let kept: gatehouse_wire::CredentialLease =
        serde_json::from_value(stored[0].value.clone()).unwrap();
    assert_eq!(kept, long_lease);
}

async fn setup_two_team_grants(fixture: &Fixture) -> (TeamRecord, TeamRecord, CredentialRecord) {
    let cred = fixture
        .vault
        .put(
            fixture.admin,
            fixture.metadata(CredentialOwner::Server),
            SecretString::new("alt-grant-secret"),
            None,
        )
        .await
        .unwrap();
    let team_a = fixture
        .vault
        .create_team(
            fixture.admin,
            Team {
                id: "team-a".into(),
                name: "Team A".into(),
                members: BTreeSet::from([fixture.user.actor_id]),
                is_active: true,
            },
        )
        .await
        .unwrap();
    let team_b = fixture
        .vault
        .create_team(
            fixture.admin,
            Team {
                id: "team-b".into(),
                name: "Team B".into(),
                members: BTreeSet::from([fixture.user.actor_id]),
                is_active: true,
            },
        )
        .await
        .unwrap();
    let cred = fixture
        .vault
        .grant(
            fixture.admin,
            "provider-key",
            UseGrant {
                subject: CredentialSubject::Team("team-a".into()),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            cred.revision,
        )
        .await
        .unwrap();
    let cred = fixture
        .vault
        .grant(
            fixture.admin,
            "provider-key",
            UseGrant {
                subject: CredentialSubject::Team("team-b".into()),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            cred.revision,
        )
        .await
        .unwrap();
    (team_a, team_b, cred)
}

#[tokio::test]
async fn alternate_valid_grant_check_handles_teams_direct_retirement_and_disablement() {
    let fixture = Fixture::new().await;
    let (team_a, team_b, cred) = setup_two_team_grants(&fixture).await;
    assert!(
        fixture
            .vault
            .is_credential_authorized_for_actor(fixture.user.actor_id, "provider-key")
            .await
            .unwrap()
    );
    // Remove user from Team A: Team B still authorizes access.
    fixture
        .vault
        .set_members(fixture.admin, "team-a", BTreeSet::new(), team_a.revision)
        .await
        .unwrap();
    assert!(
        fixture
            .vault
            .is_credential_authorized_for_actor(fixture.user.actor_id, "provider-key")
            .await
            .unwrap()
    );
    // Deactivate Team B: no alternate grant remains.
    fixture
        .vault
        .update_team(
            fixture.admin,
            Team {
                is_active: false,
                ..team_b.team
            },
            team_b.revision,
        )
        .await
        .unwrap();
    assert!(
        !fixture
            .vault
            .is_credential_authorized_for_actor(fixture.user.actor_id, "provider-key")
            .await
            .unwrap()
    );
    // Direct grant restores access, then retiring credential blocks it.
    let cred = fixture
        .vault
        .grant(
            fixture.admin,
            "provider-key",
            UseGrant {
                subject: CredentialSubject::User(fixture.user.actor_id),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            cred.revision,
        )
        .await
        .unwrap();
    assert!(
        fixture
            .vault
            .is_credential_authorized_for_actor(fixture.user.actor_id, "provider-key")
            .await
            .unwrap()
    );
    fixture
        .vault
        .set_active(fixture.admin, "provider-key", false, cred.revision)
        .await
        .unwrap();
    assert!(
        !fixture
            .vault
            .is_credential_authorized_for_actor(fixture.user.actor_id, "provider-key")
            .await
            .unwrap()
    );
}

fn synthetic_openssh_key(algo: &str) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    fn push_ssh_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
        out.extend_from_slice(&u32::try_from(bytes.len()).unwrap().to_be_bytes());
        out.extend_from_slice(bytes);
    }
    let mut pub_blob = Vec::new();
    push_ssh_bytes(&mut pub_blob, algo.as_bytes());
    push_ssh_bytes(&mut pub_blob, &[7_u8; 32]);

    let mut raw = b"openssh-key-v1\0".to_vec();
    push_ssh_bytes(&mut raw, b"none");
    push_ssh_bytes(&mut raw, b"none");
    push_ssh_bytes(&mut raw, b"");
    raw.extend_from_slice(&1_u32.to_be_bytes());
    push_ssh_bytes(&mut raw, &pub_blob);
    push_ssh_bytes(&mut raw, &[0_u8; 16]);

    let mut b64 = String::new();
    for chunk in raw.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        b64.push(TABLE[usize::from(b0 >> 2)] as char);
        b64.push(TABLE[usize::from(((b0 & 0x03) << 4) | (b1 >> 4))] as char);
        b64.push(if chunk.len() > 1 {
            TABLE[usize::from(((b1 & 0x0f) << 2) | (b2 >> 6))] as char
        } else {
            '='
        });
        b64.push(if chunk.len() > 2 {
            TABLE[usize::from(b2 & 0x3f)] as char
        } else {
            '='
        });
    }
    format!(
        "-----BEGIN {label}-----\n{b64}\n-----END {label}-----\n",
        label = "OPENSSH PRIVATE KEY"
    )
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn egress_injection_and_git_ssh_proxy_validation_and_jit_redemption_denial() {
    let fixture = Fixture::new().await;
    let mut revocations = fixture.vault.subscribe_revocations();

    // Valid EgressInjection credential with egress:* wildcard recipient.
    let mut egress_meta = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    egress_meta.id = "egress-api".into();
    egress_meta.allowed_environment_names = vec![];
    egress_meta.allowed_deliveries = vec![Delivery {
        purpose: CredentialPurpose::EgressInjection,
        recipient: "egress:*".into(),
    }];
    let saved = fixture
        .vault
        .put(
            fixture.user,
            egress_meta,
            SecretString::new("real-egress-secret"),
            None,
        )
        .await
        .unwrap();

    // Tier 1 lease succeeds, JIT redemption is hard-denied.
    let lease = fixture
        .vault
        .lease(
            fixture.user,
            LeaseRequest {
                credential_id: "egress-api".into(),
                session_id: fixture.session,
                environment_name: "EGRESS_INJECTION".into(),
                purpose: CredentialPurpose::EgressInjection,
                recipient: "egress:anthropic_api".into(),
                ttl_seconds: 60,
            },
        )
        .await
        .unwrap();
    let denied = fixture
        .vault
        .redeem_for_machine("machine-1", true, &lease)
        .await;
    assert!(matches!(denied, Err(VaultError::Denied)));
    let redeemed = fixture
        .vault
        .redeem_for_machine("machine-1", false, &lease)
        .await
        .unwrap();
    assert_eq!(redeemed.expose_secret(), "real-egress-secret");

    // In-process Tier 2 resolution works until credential is deactivated.
    let resolved = fixture
        .vault
        .resolve_egress_secret(
            fixture.session,
            fixture.user.actor_id,
            "egress-api",
            CredentialPurpose::EgressInjection,
            "egress:anthropic_api",
        )
        .await
        .unwrap();
    assert_eq!(resolved.as_str(), "real-egress-secret");

    fixture
        .vault
        .set_active(fixture.user, "egress-api", false, saved.revision)
        .await
        .unwrap();
    let notice = revocations.try_recv().unwrap();
    assert_eq!(notice.credential_id, "egress-api");
    assert_eq!(notice.reason, "deactivated");

    let after_revoke = fixture
        .vault
        .resolve_egress_secret(
            fixture.session,
            fixture.user.actor_id,
            "egress-api",
            CredentialPurpose::EgressInjection,
            "egress:anthropic_api",
        )
        .await;
    assert!(matches!(after_revoke, Err(VaultError::Denied)));

    // GitSshProxy accepts Ed25519 and rejects RSA with an actionable error.
    let mut ssh_meta = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    ssh_meta.id = "forge-ssh".into();
    ssh_meta.allowed_environment_names = vec![];
    ssh_meta.allowed_deliveries = vec![Delivery {
        purpose: CredentialPurpose::GitSshProxy,
        recipient: "git-ssh:forge_ssh".into(),
    }];
    let rsa_err = fixture
        .vault
        .put(
            fixture.user,
            ssh_meta.clone(),
            SecretString::new(synthetic_openssh_key("ssh-rsa")),
            None,
        )
        .await
        .unwrap_err();
    assert!(rsa_err.to_string().contains("RSA"));

    fixture
        .vault
        .put(
            fixture.user,
            ssh_meta,
            SecretString::new(synthetic_openssh_key("ssh-ed25519")),
            None,
        )
        .await
        .unwrap();
    let pub_line = fixture
        .vault
        .resolve_ssh_public_key(fixture.user, "forge-ssh")
        .await
        .unwrap();
    assert!(pub_line.starts_with("ssh-ed25519 "));
}

/// `SecretPolicy` exactly as 0.4.0 serialized it, the associated data of every row it sealed.
#[derive(serde::Serialize)]
struct PolicyV0_4 {
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    metadata: CredentialMetadata,
    version: u64,
    grants: Vec<UseGrant>,
}

/// Writes a credential row the way 0.4.0 sealed and stored it.
async fn insert_v0_4_row(fixture: &Fixture, metadata: CredentialMetadata, value: &str) {
    let key = metadata.id.clone();
    insert_v0_4_row_at(fixture, &key, metadata, value).await;
}

/// A 0.4 row filed under `key`, which a damaged or hand-copied database may hold.
async fn insert_v0_4_row_at(
    fixture: &Fixture,
    key: &str,
    metadata: CredentialMetadata,
    value: &str,
) {
    let policy = PolicyV0_4 {
        source: None,
        metadata,
        version: 1,
        grants: Vec::new(),
    };
    let encrypted = fixture
        .vault
        .key
        .encrypt(&serde_json::to_vec(&policy).unwrap(), value.as_bytes())
        .unwrap();
    let row = serde_json::json!({ "policy": policy, "encrypted": encrypted });
    fixture
        .store
        .apply(vec![Change {
            kind: "credentials".into(),
            id: key.into(),
            expected_revision: None,
            value: Some(row),
        }])
        .await
        .unwrap();
}

#[tokio::test]
async fn a_credential_sealed_by_0_4_reads_leases_and_reseeds_without_a_write() {
    let fixture = Fixture::new().await;
    let metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    insert_v0_4_row(&fixture, metadata.clone(), "legacy-value").await;
    let before = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();

    let record = fixture
        .vault
        .get(fixture.user, "provider-key")
        .await
        .unwrap();
    assert_eq!(
        (
            record.version,
            record.value_version,
            record.value_origin,
            record.api_value_version
        ),
        (1, 1, ValueOrigin::Api, 1)
    );
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let secret = fixture.vault.redeem("machine-1", &lease).await.unwrap();
    assert_eq!(secret.expose_secret(), "legacy-value");

    let (_, wrote) = fixture
        .vault
        .ensure_credential(
            fixture.user,
            metadata.clone(),
            SecretString::new("legacy-value"),
        )
        .await
        .unwrap();
    assert!(!wrote);
    let after = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (after.revision, &after.value),
        (before.revision, &before.value)
    );

    let (record, wrote) = fixture
        .vault
        .ensure_credential(
            fixture.user,
            metadata.clone(),
            SecretString::new("rotated-value"),
        )
        .await
        .unwrap();
    assert!(wrote);
    assert_eq!(
        (
            record.value_version,
            record.value_origin,
            record.api_value_version
        ),
        (2, ValueOrigin::Api, 2)
    );
    let (_, wrote) = fixture
        .vault
        .ensure_credential(fixture.user, metadata, SecretString::new("rotated-value"))
        .await
        .unwrap();
    assert!(
        !wrote,
        "a row the new code wrote must open and compare equal"
    );
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let secret = fixture.vault.redeem("machine-1", &lease).await.unwrap();
    assert_eq!(secret.expose_secret(), "rotated-value");
}

#[tokio::test]
async fn a_credential_sealed_by_0_4_takes_a_native_auth_refresh() {
    let fixture = Fixture::new().await;
    let mut metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    metadata.allowed_environment_names = vec!["HARNESS_AUTH_FILE".into()];
    metadata.allowed_deliveries = vec![Delivery {
        purpose: CredentialPurpose::HarnessAuthFile,
        recipient: "codex".into(),
    }];
    let auth = |token: &str| format!(r#"{{"tokens":{{"access_token":"{token}"}}}}"#);
    insert_v0_4_row(&fixture, metadata, &auth("old")).await;
    let session = fixture
        .store
        .get("sessions", &fixture.session.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut session_value = session.value;
    session_value["credential_requests"] = serde_json::json!([LeaseRequest {
        environment_name: "HARNESS_AUTH_FILE".into(),
        purpose: CredentialPurpose::HarnessAuthFile,
        recipient: "codex".into(),
        ..fixture.request()
    }]);
    let document = |kind: &str, id: &str, value: serde_json::Value| Change {
        kind: kind.into(),
        id: id.into(),
        expected_revision: None,
        value: Some(value),
    };
    fixture.store.apply(vec![
        Change { expected_revision: Some(session.revision), ..document("sessions", &fixture.session.to_string(), session_value) },
        document("session_providers", &fixture.session.to_string(),
            serde_json::json!({"account_id": "account-1", "provider_id": "provider-1"})),
        document("provider_accounts", "account-1", serde_json::json!({"provider_id": "provider-1",
            "enabled": true, "credential_id": "provider-key", "allowed_profiles": [fixture.profile]})),
        document("providers", "provider-1", serde_json::json!({"kind": "codex_subscription", "enabled": true})),
    ]).await.unwrap();

    let refresh = gatehouse_wire::AuthRefreshMetadata {
        session_id: fixture.session,
        credential_id: "provider-key".into(),
        expected_version: 1,
        harness: HarnessKind::Codex,
    };
    let version = fixture
        .vault
        .refresh_native_auth("machine-1", &refresh, SecretString::new(auth("new")))
        .await
        .unwrap();
    assert_eq!(version, 2);
    let record = fixture
        .vault
        .get(fixture.user, "provider-key")
        .await
        .unwrap();
    assert_eq!(
        (
            record.value_version,
            record.value_origin,
            record.api_value_version
        ),
        (2, ValueOrigin::Refresh, 1)
    );
    let (_, stored) = fixture.vault.load("provider-key").await.unwrap();
    assert_eq!(
        fixture.vault.decrypt(&stored).unwrap().expose_secret(),
        auth("new")
    );
}

#[tokio::test]
async fn a_reseal_moves_legacy_rows_once_and_keeps_their_policy() {
    let fixture = Fixture::new().await;
    let metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    insert_v0_4_row(&fixture, metadata.clone(), "legacy-value").await;
    let legacy = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    assert!(legacy.value.get("associated_data").is_none());

    let vault = &fixture.vault;
    assert_eq!(
        vault.legacy_credential_ids().await.unwrap(),
        ["provider-key"]
    );
    let outcome = vault.reseal_legacy_credentials().await.unwrap();
    assert_eq!(outcome.resealed, ["provider-key"]);
    assert!(outcome.skipped.is_empty() && outcome.failed.is_empty());
    let resealed = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resealed.value["associated_data"], 2);
    assert_eq!(resealed.value["policy"], legacy.value["policy"]);
    assert_ne!(resealed.value["encrypted"], legacy.value["encrypted"]);
    let lease = vault.lease(fixture.user, fixture.request()).await.unwrap();
    let secret = vault.redeem("machine-1", &lease).await.unwrap();
    assert_eq!(secret.expose_secret(), "legacy-value");

    assert_eq!(
        vault.reseal_legacy_credentials().await.unwrap(),
        ResealOutcome::default()
    );
    assert_eq!(
        vault.legacy_credential_ids().await.unwrap(),
        Vec::<String>::new()
    );
    let again = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (again.revision, &again.value),
        (resealed.revision, &resealed.value)
    );
    let (_, wrote) = vault
        .ensure_credential(fixture.user, metadata, SecretString::new("legacy-value"))
        .await
        .unwrap();
    assert!(
        !wrote,
        "a resealed row compares equal and the seed writes nothing"
    );
}

#[tokio::test]
async fn a_reseal_leaves_a_row_filed_under_another_key_alone() {
    // "old-copy" lists first, at the same revision as the row its policy names.
    let fixture = Fixture::new().await;
    let metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    insert_v0_4_row(&fixture, metadata.clone(), "real-value").await;
    insert_v0_4_row_at(&fixture, "old-copy", metadata, "stale-value").await;
    let real = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();

    let outcome = fixture.vault.reseal_legacy_credentials().await.unwrap();
    assert_eq!(outcome.resealed, ["provider-key"]);
    assert_eq!(outcome.skipped, ["old-copy"]);
    let after = fixture
        .store
        .get("credentials", "provider-key")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        after.revision,
        real.revision + 1,
        "written once, by its own row"
    );
    let lease = fixture
        .vault
        .lease(fixture.user, fixture.request())
        .await
        .unwrap();
    let secret = fixture.vault.redeem("machine-1", &lease).await.unwrap();
    assert_eq!(secret.expose_secret(), "real-value");
    let stale = fixture
        .store
        .get("credentials", "old-copy")
        .await
        .unwrap()
        .unwrap();
    assert!(stale.value.get("associated_data").is_none());
}

#[tokio::test]
async fn a_document_bound_row_opens_whatever_the_struct_reads_and_refuses_edits() {
    let fixture = Fixture::new().await;
    let metadata = fixture.metadata(CredentialOwner::User(fixture.user.actor_id));
    let record = fixture
        .vault
        .put(
            fixture.user,
            metadata,
            SecretString::new("bound-value"),
            None,
        )
        .await
        .unwrap();
    let (_, stored) = fixture.vault.load(&record.metadata.id).await.unwrap();
    let policy = stored.into_policy();
    let mut document = serde_json::to_value(&policy).unwrap();
    // A key the struct no longer reads: the struct re-serializes without it, the document keeps it.
    document["retired_field"] = serde_json::json!(true);
    let sealed = crate::model::StoredCredential::seal_document(
        &fixture.vault.key,
        policy,
        document,
        &SecretString::new("bound-value"),
    )
    .unwrap();
    let row = serde_json::to_value(&sealed).unwrap();
    let write = |value: serde_json::Value, revision: u64| Change {
        kind: "credentials".into(),
        id: "provider-key".into(),
        expected_revision: Some(revision),
        value: Some(value),
    };
    let revision = fixture
        .store
        .apply(vec![write(row.clone(), record.revision)])
        .await
        .unwrap()[0]
        .revision
        .unwrap();
    let (_, read) = fixture.vault.load("provider-key").await.unwrap();
    assert_eq!(
        fixture.vault.decrypt(&read).unwrap().expose_secret(),
        "bound-value"
    );

    let mut tampered = [row.clone(), row.clone(), row];
    tampered[0]["policy"]["metadata"]["allowed_profiles"] = serde_json::json!([ProfileId::new()]);
    tampered[1]["policy"]["version"] = serde_json::json!(9);
    tampered[2]
        .as_object_mut()
        .unwrap()
        .remove("associated_data");
    let mut revision = revision;
    for row in tampered {
        revision = fixture
            .store
            .apply(vec![write(row, revision)])
            .await
            .unwrap()[0]
            .revision
            .unwrap();
        let (_, read) = fixture.vault.load("provider-key").await.unwrap();
        assert!(matches!(
            fixture.vault.decrypt(&read),
            Err(VaultError::Encryption)
        ));
    }
}
