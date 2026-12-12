use std::path::Path;

use gatehouse_wire::{ExecutionTarget, HarnessKind};
use orch_config::{BackendSelection, ConfigArgs, MapEnvironment, OrchestratorConfig};

use super::app::execution_target;
use gatehouse_cli::IdentityArgs;

#[test]
fn docker_execution_uses_the_harness_image_and_identity() {
    let mut environment = MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_BACKEND", "docker");
    environment.insert("GATEHOUSE_ORCH_DOCKER_NETWORK", "bridge");
    environment.insert("GATEHOUSE_ORCH_DOCKER_UID", "1200");
    environment.insert("GATEHOUSE_ORCH_DOCKER_GID", "1300");
    environment.insert("GATEHOUSE_ORCH_CODEX_ENABLED", "true");
    environment.insert("GATEHOUSE_ORCH_CLAUDE_ENABLED", "false");
    environment.insert("GATEHOUSE_ORCH_OPENCODE_ENABLED", "false");
    environment.insert(
        "GATEHOUSE_ORCH_CODEX_IMAGE",
        format!("codex@sha256:{}", "a".repeat(64)),
    );
    let config =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &environment, Path::new("/work"))
            .unwrap();
    assert_eq!(config.backend, BackendSelection::Docker);
    assert!(matches!(
        execution_target(&config, HarnessKind::Codex, None, &IdentityArgs::default()).unwrap(),
        ExecutionTarget::Docker {
            uid: 1200,
            gid: 1300,
            ..
        }
    ));
}

#[test]
fn credential_import_is_explicit_provider_scoped_and_redacted() {
    use gatehouse_wire::{
        ActorId, CommandId, HarnessOptions, ProfileId, SessionId, SessionIdentity,
        StartSessionEnvelope, StartSessionRequest,
    };
    let actor = ActorId::new();
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor,
            profile_id: ProfileId::new(),
            harness: HarnessKind::OpenCode,
            workspace: "/workspace".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [gatehouse_wire::SessionAction::Start].into_iter().collect(),
        },
    };
    let credentials = super::credentials::session_credentials_from(
        &envelope,
        &["LITELLM_API_KEY".into()],
        |name| {
            assert_eq!(name, "LITELLM_API_KEY");
            Some("mock-provider-secret".into())
        },
    )
    .unwrap()
    .unwrap();
    let mut spec = orch_runtime::LaunchSpec::new("opencode", "/workspace", "/home/agent");
    credentials
        .secrets
        .apply_to(credentials.broker.as_ref(), &mut spec, 0)
        .unwrap();
    assert_eq!(spec.environment.len(), 1);
    assert!(!format!("{spec:?}").contains("mock-provider-secret"));
    assert!(
        super::credentials::session_credentials_from(&envelope, &["PATH".into()], |_| panic!(
            "must reject before reading environment"
        ))
        .is_err()
    );
    let mut other_session = envelope.clone();
    other_session.request.session_id = SessionId::new();
    assert!(
        credentials
            .secrets
            .ensure_assignment(&other_session)
            .is_err()
    );
}

#[test]
fn build_control_network_config_rejects_malformed_upstream_ca_pem() {
    let dir = tempfile::tempdir().unwrap();
    let bad_ca = dir.path().join("bad-ca.pem");
    std::fs::write(&bad_ca, b"not a valid pem certificate").unwrap();
    let mut environment = MapEnvironment::default();
    environment.insert("GATEHOUSE_ORCH_NETWORK_ENABLED", "true");
    environment.insert(
        "GATEHOUSE_ORCH_NETWORK_UPSTREAM_CA_FILES",
        bad_ca.to_str().unwrap(),
    );
    let config =
        OrchestratorConfig::resolve_with(&ConfigArgs::default(), &environment, dir.path()).unwrap();
    let err = super::build_control_network_config(&config)
        .err()
        .expect("malformed upstream CA PEM must fail fast at startup");
    assert!(err.to_string().contains("valid PEM"));
}
