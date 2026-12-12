use crate::*;
use gatehouse_wire::{
    ActorId, CredentialLease, CredentialOwner, CredentialPurpose, CredentialSubject, HarnessKind,
    ProfileId, SessionId,
};
use orch_runtime::{LaunchSpec, SecretString};

fn fixture() -> (
    CredentialLease,
    SessionCredentialScope,
    CredentialPolicy,
    AccessFacts,
) {
    let scope = SessionCredentialScope {
        actor_id: ActorId::new(),
        session_id: SessionId::new(),
        orchestrator_id: "orch-1".into(),
        profile_id: ProfileId::new(),
        harness: HarnessKind::OpenCode,
    };
    let lease = CredentialLease {
        credential_id: "credential-1".into(),
        version: 1,
        actor_id: scope.actor_id,
        session_id: scope.session_id,
        orchestrator_id: scope.orchestrator_id.clone(),
        profile_id: scope.profile_id,
        harness: scope.harness,
        environment_name: "API_KEY".into(),
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "provider".into(),
        expires_at_unix_seconds: 200,
    };
    let policy = CredentialPolicy {
        credential_id: lease.credential_id.clone(),
        version: 1,
        owner: CredentialOwner::Server,
        is_active: true,
        allowed_profiles: vec![scope.profile_id],
        allowed_harnesses: vec![scope.harness],
        allowed_environment_names: vec!["API_KEY".into()],
        allowed_deliveries: vec![(lease.purpose, lease.recipient.clone())],
        grants: vec![CredentialUseGrant {
            subject: CredentialSubject::Team("team-1".into()),
            is_active: true,
            expires_at_unix_seconds: Some(180),
        }],
    };
    let facts = AccessFacts {
        actor_id: scope.actor_id,
        is_actor_active: true,
        active_team_ids: vec!["team-1".into()],
        is_profile_use_allowed: true,
        is_workspace_use_allowed: true,
    };
    (lease, scope, policy, facts)
}

#[test]
fn current_membership_and_denies_control_access() {
    let (lease, scope, policy, mut facts) = fixture();
    assert!(authorize(&lease, &scope, &policy, &facts, 100).is_ok());
    facts.active_team_ids.clear();
    assert!(authorize(&lease, &scope, &policy, &facts, 100).is_err());
    facts.active_team_ids.push("team-1".into());
    facts.is_profile_use_allowed = false;
    assert!(authorize(&lease, &scope, &policy, &facts, 100).is_err());
}

#[test]
fn personal_credentials_ignore_team_grants() {
    let (lease, scope, mut policy, facts) = fixture();
    policy.owner = CredentialOwner::User(ActorId::new());
    assert!(authorize(&lease, &scope, &policy, &facts, 100).is_err());
    policy.owner = CredentialOwner::User(scope.actor_id);
    assert!(authorize(&lease, &scope, &policy, &facts, 100).is_ok());
}

#[test]
fn version_scope_recipient_and_expiry_are_bound() {
    let (lease, scope, policy, facts) = fixture();
    for changed in [
        CredentialLease {
            session_id: SessionId::new(),
            ..lease.clone()
        },
        CredentialLease {
            orchestrator_id: "another".into(),
            ..lease.clone()
        },
        CredentialLease {
            version: 2,
            ..lease.clone()
        },
        CredentialLease {
            recipient: "another".into(),
            ..lease.clone()
        },
        CredentialLease {
            purpose: CredentialPurpose::RegistryPull,
            ..lease.clone()
        },
        CredentialLease {
            profile_id: ProfileId::new(),
            ..lease.clone()
        },
    ] {
        assert!(authorize(&changed, &scope, &policy, &facts, 100).is_err());
    }
    assert!(authorize(&lease, &scope, &policy, &facts, 180).is_err());
    assert!(authorize(&lease, &scope, &policy, &facts, 200).is_err());
}

struct Authority(CredentialPolicy, AccessFacts);
impl CredentialAuthority for Authority {
    fn current_access(
        &self,
        _: &CredentialLease,
        _: &SessionCredentialScope,
    ) -> Result<(CredentialPolicy, AccessFacts), SecretError> {
        Ok((self.0.clone(), self.1.clone()))
    }
}
struct Source;
impl CredentialSource for Source {
    fn load(&self, _: &str, _: u64) -> Result<SecretString, SecretError> {
        Ok(SecretString::new("test-secret-value"))
    }
}

#[test]
fn injection_redacts_and_rechecks_revocation_without_partial_mutation() {
    let (lease, scope, policy, facts) = fixture();
    let secrets = SessionSecrets::new(scope, vec![lease]).unwrap();
    let mut broker = AuthorizedCredentialBroker {
        authority: Authority(policy, facts),
        source: Source,
    };
    let mut spec = LaunchSpec::new("test", "/workspace", "/home/agent");
    secrets.apply_to(&broker, &mut spec, 100).unwrap();
    assert!(!format!("{spec:?}").contains("test-secret-value"));
    assert!(spec.environment.iter().all(|(_, value)| value.is_secret()));
    assert!(secrets.apply_to(&broker, &mut spec, 100).is_err());
    broker.authority.1.is_actor_active = false;
    assert!(secrets.ensure_current(&broker, 100).is_err());
    let mut clean = LaunchSpec::new("test", "/workspace", "/home/agent");
    assert!(secrets.apply_to(&broker, &mut clean, 100).is_err());
    assert!(clean.environment.is_empty());
}

#[test]
fn registry_config_is_private_scoped_and_removed() {
    let (mut lease, scope, mut policy, facts) = fixture();
    lease.purpose = CredentialPurpose::RegistryPull;
    lease.recipient = "registry.example.test:5000".into();
    policy.allowed_deliveries = vec![(lease.purpose, lease.recipient.clone())];
    let broker = AuthorizedCredentialBroker {
        authority: Authority(policy, facts),
        source: Source,
    };
    assert!(SessionSecrets::new(scope.clone(), vec![lease.clone()]).is_err());
    let config = RegistryCredentials::redeem(&broker, &lease, &scope, "robot", 100).unwrap();
    let path = config.config_directory().join("config.json");
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(value["auths"][&lease.recipient]["auth"].is_string());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    drop(config);
    assert!(!path.exists());
}

struct NativeSource;
impl CredentialSource for NativeSource {
    fn load(&self, _: &str, _: u64) -> Result<SecretString, SecretError> {
        Ok(SecretString::new(
            r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"mock-account"}}"#,
        ))
    }
}
#[test]
fn native_auth_is_a_typed_file_with_current_grant_checks() {
    let (mut lease, mut scope, mut policy, facts) = fixture();
    scope.harness = HarnessKind::Claude;
    lease.harness = HarnessKind::Claude;
    lease.purpose = CredentialPurpose::HarnessAuthFile;
    lease.recipient = "claude".into();
    lease.environment_name = "HARNESS_AUTH_FILE".into();
    policy.allowed_harnesses = vec![HarnessKind::Claude];
    policy.allowed_environment_names = vec!["HARNESS_AUTH_FILE".into()];
    policy.allowed_deliveries = vec![(lease.purpose, lease.recipient.clone())];
    let secrets = SessionSecrets::new(scope, vec![lease]).unwrap();
    let mut broker = AuthorizedCredentialBroker {
        authority: Authority(policy, facts),
        source: NativeSource,
    };
    let mut spec = LaunchSpec::new("claude", "/workspace", "/home/agent");
    secrets.apply_to(&broker, &mut spec, 100).unwrap();
    assert_eq!(spec.auth_files.len(), 1);
    assert!(spec.environment.is_empty());
    assert!(!format!("{spec:?}").contains("mock-account"));
    broker.authority.1.is_actor_active = false;
    let mut clean = LaunchSpec::new("claude", "/workspace", "/home/agent");
    assert!(secrets.apply_to(&broker, &mut clean, 100).is_err());
    assert!(
        clean.auth_files.is_empty(),
        "not empty: {:?}",
        clean.auth_files
    );
}

struct MixedBroker;
impl crate::CredentialBroker for MixedBroker {
    fn redeem(
        &self,
        lease: &gatehouse_wire::CredentialLease,
        _: &SessionCredentialScope,
        _: u64,
    ) -> Result<SecretString, SecretError> {
        if lease.purpose == CredentialPurpose::HarnessAuthFile {
            Ok(SecretString::new(
                r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"mock-account"}}"#,
            ))
        } else {
            Ok(SecretString::new("mock-deploy-token"))
        }
    }
}
#[test]
fn native_auth_combines_with_general_secrets_but_not_provider_overrides() {
    let (mut lease, mut scope, _, _) = fixture();
    scope.harness = HarnessKind::Claude;
    lease.harness = HarnessKind::Claude;
    let mut environment = lease.clone();
    environment.environment_name = "DEPLOY_TOKEN".into();
    environment.recipient = "harness".into();
    lease.purpose = CredentialPurpose::HarnessAuthFile;
    lease.environment_name = "HARNESS_AUTH_FILE".into();
    lease.recipient = "claude".into();
    let secrets =
        SessionSecrets::new(scope.clone(), vec![lease.clone(), environment.clone()]).unwrap();
    let mut spec = LaunchSpec::new("claude", "/workspace", "/home/agent");
    secrets.apply_to(&MixedBroker, &mut spec, 100).unwrap();
    assert_eq!(spec.auth_files.len(), 1);
    assert!(
        spec.environment
            .iter()
            .any(|(name, value)| name == "DEPLOY_TOKEN" && value.expose() == "mock-deploy-token")
    );
    environment.environment_name = "ANTHROPIC_API_KEY".into();
    let conflicting = SessionSecrets::new(scope, vec![lease, environment]).unwrap();
    let mut clean = LaunchSpec::new("claude", "/workspace", "/home/agent");
    assert!(matches!(
        conflicting.apply_to(&MixedBroker, &mut clean, 100),
        Err(SecretError::EnvironmentConflict)
    ));
    assert!(
        clean.auth_files.is_empty(),
        "not empty: {:?}",
        clean.auth_files
    );
    assert!(clean.environment.is_empty());
}

struct StaticBroker(String);
impl crate::CredentialBroker for StaticBroker {
    fn redeem(
        &self,
        _: &gatehouse_wire::CredentialLease,
        _: &SessionCredentialScope,
        _: u64,
    ) -> Result<SecretString, SecretError> {
        Ok(SecretString::new(self.0.clone()))
    }
}

fn bedrock_launch_spec(region: &str) -> LaunchSpec {
    let mut spec = LaunchSpec::new("claude", "/workspace", "/home/agent");
    spec.environment
        .insert_plain("CLAUDE_CODE_USE_BEDROCK", "1")
        .unwrap();
    spec.environment.insert_plain("AWS_REGION", region).unwrap();
    spec
}

#[test]
fn bedrock_lease_delivers_coherent_secret_env_bundle_and_blocks_conflicts() {
    let (mut lease, mut scope, _, _) = fixture();
    scope.harness = HarnessKind::Claude;
    lease.harness = HarnessKind::Claude;
    lease.environment_name = "BEDROCK_CREDENTIALS".into();
    lease.recipient = "provider".into();
    lease.purpose = CredentialPurpose::HarnessEnvironment;

    let secrets = SessionSecrets::new(scope, vec![lease]).unwrap();
    let mut missing_routing = LaunchSpec::new("claude", "/workspace", "/home/agent");
    assert!(matches!(
        secrets.apply_to(
            &StaticBroker("bearer-tok".into()),
            &mut missing_routing,
            100
        ),
        Err(SecretError::EnvironmentConflict)
    ));
    assert!(missing_routing.environment.is_empty());

    let mut bearer_spec = bedrock_launch_spec("us-east-1");
    secrets
        .apply_to(
            &StaticBroker("bedrock-bearer-tok".into()),
            &mut bearer_spec,
            100,
        )
        .unwrap();
    assert!(!format!("{bearer_spec:?}").contains("bedrock-bearer-tok"));
    assert!(
        bearer_spec
            .environment
            .iter()
            .any(|(k, v)| k == "AWS_BEARER_TOKEN_BEDROCK"
                && v.is_secret()
                && v.expose() == "bedrock-bearer-tok")
    );
    assert!(
        !bearer_spec
            .environment
            .iter()
            .any(|(k, _)| k == "BEDROCK_CREDENTIALS")
    );

    let mut aws_spec = bedrock_launch_spec("eu-central-1");
    let json = r#"{"access_key_id":"AKIAEXAMPLEKEY123456","secret_access_key":"sec-key","session_token":"sess-tok"}"#;
    secrets
        .apply_to(&StaticBroker(json.into()), &mut aws_spec, 100)
        .unwrap();
    assert!(!format!("{aws_spec:?}").contains("sec-key"));
    assert!(
        aws_spec
            .environment
            .iter()
            .any(|(k, v)| k == "AWS_ACCESS_KEY_ID"
                && v.is_secret()
                && v.expose() == "AKIAEXAMPLEKEY123456")
    );
    assert!(
        aws_spec
            .environment
            .iter()
            .any(|(k, v)| k == "AWS_SECRET_ACCESS_KEY" && v.is_secret() && v.expose() == "sec-key")
    );
    assert!(
        aws_spec
            .environment
            .iter()
            .any(|(k, v)| k == "AWS_SESSION_TOKEN" && v.is_secret() && v.expose() == "sess-tok")
    );

    let mut conflicting = bedrock_launch_spec("us-east-1");
    conflicting
        .environment
        .insert_secret("ANTHROPIC_API_KEY", "sk-ant")
        .unwrap();
    assert!(matches!(
        secrets.apply_to(
            &StaticBroker("bedrock-bearer-tok".into()),
            &mut conflicting,
            100
        ),
        Err(SecretError::EnvironmentConflict)
    ));
}

#[test]
fn session_secrets_refuses_egress_injection_and_git_ssh_leases_and_allows_placeholders() {
    let scope = SessionCredentialScope {
        actor_id: ActorId::new(),
        session_id: SessionId::new(),
        orchestrator_id: "orch-1".into(),
        profile_id: ProfileId::new(),
        harness: HarnessKind::Claude,
    };
    for purpose in [
        CredentialPurpose::EgressInjection,
        CredentialPurpose::GitSshProxy,
    ] {
        let bad = CredentialLease {
            credential_id: "cred-egress".into(),
            version: 1,
            actor_id: scope.actor_id,
            session_id: scope.session_id,
            orchestrator_id: scope.orchestrator_id.clone(),
            profile_id: scope.profile_id,
            harness: scope.harness,
            environment_name: "API_TOKEN".into(),
            purpose,
            recipient: "egress".into(),
            expires_at_unix_seconds: 1000,
        };
        assert!(matches!(
            SessionSecrets::new(scope.clone(), vec![bad]),
            Err(SecretError::Denied)
        ));
    }

    // Credentialless placeholder in ANTHROPIC_API_KEY must not conflict with Bedrock env.
    let mut spec = bedrock_launch_spec("us-east-1");
    spec.environment
        .insert_plain("ANTHROPIC_API_KEY", "sk-ant-mochiba-demo")
        .unwrap();
    let bedrock_lease = CredentialLease {
        credential_id: "cred-bedrock".into(),
        version: 1,
        actor_id: scope.actor_id,
        session_id: scope.session_id,
        orchestrator_id: scope.orchestrator_id.clone(),
        profile_id: scope.profile_id,
        harness: scope.harness,
        environment_name: "BEDROCK_CREDENTIALS".into(),
        purpose: CredentialPurpose::HarnessEnvironment,
        recipient: "provider".into(),
        expires_at_unix_seconds: 1000,
    };
    let secrets = SessionSecrets::new(scope, vec![bedrock_lease]).unwrap();
    secrets
        .apply_to(&StaticBroker("bedrock-bearer-tok".into()), &mut spec, 100)
        .unwrap();
}
