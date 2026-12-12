use super::{input::sources, provision::provision};
use crate::Client;
use gatehouse_cli::BootstrapArgs;
use gatehouse_wire::{
    ActorId, ApprovalPolicy, ExecutionTarget, HarnessKind, ProfileId, RuntimeConstraints,
    SessionAction, SessionIdentity,
};
use mochiba_accounts::ApiTokens as _;
use mochiba_sessions::SessionPolicy as _;
use mochiba_state::{Gatehouse, Profile};
use reqwest::Method;
use serde_json::json;
use std::os::unix::fs::PermissionsExt;
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    client: Client,
    args: BootstrapArgs,
    task: tokio::task::JoinHandle<()>,
    _directory: tempfile::TempDir,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Fixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let authority = gatehouse_identity::IdentityAuthority::load_or_create(
            directory.path().join("identity"),
            now,
        )
        .unwrap();
        let store = gatehouse_store::Store::connect("sqlite::memory:")
            .await
            .unwrap();
        let vault =
            gatehouse_vault::Vault::open(store.clone(), &directory.path().join("vault.key"))
                .await
                .unwrap();
        let server = Gatehouse::new(store, Arc::new(authority)).with_vault(Arc::new(vault));
        let token = "b".repeat(64);
        server.bootstrap(ActorId::new(), &token).await.unwrap();
        let actor = server.authenticate(&token).await.unwrap();
        server
            .put_profile(
                &actor,
                None,
                Profile {
                    id: ProfileId::new(),
                    name: "local-development".into(),
                    harnesses: HarnessKind::ALL.into(),
                    workspace_roots: vec!["/workspace".into()],
                    execution: ExecutionTarget::Local {
                        identity: SessionIdentity::Daemon,
                    },
                    runtime: RuntimeConstraints::default(),
                    enabled: true,
                    max_sessions: 8,
                    allowed_actions: [SessionAction::Start].into(),
                    approval_policies: [ApprovalPolicy::Untrusted].into(),
                    skill_ids: std::collections::BTreeSet::default(),
                    tunnel_ids: std::collections::BTreeSet::new(),
                    secret_bindings: Vec::new(),
                    assets: vec![],
                    agent_tools: gatehouse_wire::AgentToolPolicy::default(),
                    allowed_mcp_server_ids: std::collections::BTreeSet::new(),
                    acp_agent_ids: ["cursor".into()].into(),
                },
            )
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut client = Client::new(
            &format!("http://{}", listener.local_addr().unwrap()),
            None,
            Duration::from_secs(10),
        )
        .unwrap();
        client.authenticate(zeroize::Zeroizing::new(token)).unwrap();
        let task = tokio::spawn(async move {
            axum::serve(listener, mochiba_router::router(server))
                .await
                .unwrap();
        });
        let claude = directory.path().join("claude.json");
        let codex = directory.path().join("codex.json");
        std::fs::write(
            &claude,
            r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"test-claude","refreshToken":"test-refresh"}}"#,
        )
        .unwrap();
        std::fs::write(
            &codex,
            r#"{"tokens":{"access_token":"test-codex","refresh_token":"test-refresh"}}"#,
        )
        .unwrap();
        Self {
            client,
            args: BootstrapArgs {
                profile: "local-development".into(),
                claude_auth_file: Some(claude),
                codex_auth_file: Some(codex),
                opencode_base_url: None,
                opencode_models: None,
            },
            task,
            _directory: directory,
        }
    }
}

#[tokio::test]
async fn imports_every_source_through_http_and_preserves_existing_accounts() {
    let fixture = Fixture::new().await;
    let read = bootstrap_secret;
    let result = provision(
        &fixture.client,
        &fixture.args,
        sources(&fixture.args, read).unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(result["created"].as_array().unwrap().len(), 7);
    assert_eq!(
        result["needs_configuration"],
        json!(["Development LiteLLM"])
    );
    let credentials = fixture
        .client
        .request(Method::GET, "/api/v1/credentials", None)
        .await
        .unwrap();
    assert_eq!(credentials.as_array().unwrap().len(), 7);
    assert!(!credentials.to_string().contains("mock-bootstrap-secret"));
    let opencode = credentials
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["metadata"]["label"] == "Development OpenCode Zen")
        .unwrap();
    assert_eq!(
        opencode["metadata"]["allowed_harnesses"],
        json!(["open_code"])
    );
    let accounts = fixture
        .client
        .request(Method::GET, "/api/v1/provider-accounts", None)
        .await
        .unwrap();
    assert_eq!(accounts.as_array().unwrap().len(), 7);
    let litellm = accounts
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["value"]["label"] == "Development LiteLLM")
        .unwrap();
    assert_eq!(litellm["value"]["enabled"], false);
    let account = &accounts[0];
    let mut edited = account["value"].clone();
    edited["label"] = json!("Edited in Settings");
    edited["enabled"] = json!(false);
    let path = format!(
        "/api/v1/provider-accounts/{}",
        edited["id"].as_str().unwrap()
    );
    fixture
        .client
        .request(
            Method::PUT,
            &path,
            Some(&json!({"expected_revision":account["revision"],"value":edited})),
        )
        .await
        .unwrap();
    let result = provision(
        &fixture.client,
        &fixture.args,
        sources(&fixture.args, |key| {
            read(key).map(|_| "changed-input".into())
        })
        .unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(result["created"], json!([]));
    assert_eq!(result["existing"].as_array().unwrap().len(), 7);
    let accounts = fixture
        .client
        .request(Method::GET, "/api/v1/provider-accounts", None)
        .await
        .unwrap();
    assert!(
        accounts
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["value"] == edited)
    );
    assert_eq!(
        fixture
            .client
            .request(Method::GET, "/api/v1/credentials", None)
            .await
            .unwrap(),
        credentials
    );
}

#[tokio::test]
async fn schema_rejection_explains_failure_without_echoing_credential_values() {
    let fixture = Fixture::new().await;
    let error = fixture
        .client
        .request(
            Method::PUT,
            "/api/v1/credentials/invalid",
            Some(&json!({
                "metadata": {"owner": "private-invalid-owner"}, "value": "private-key-material"
            })),
        )
        .await
        .unwrap_err();
    assert!(matches!(error, crate::ApiError::Http { status: 422, .. }));
    let message = error.to_string();
    assert!(message.contains("endpoint schema"));
    assert!(!message.contains("private-"));
}

#[tokio::test]
async fn custom_opencode_and_zen_bootstrap_into_separate_typed_accounts() {
    let mut fixture = Fixture::new().await;
    fixture.args.claude_auth_file = None;
    fixture.args.codex_auth_file = None;
    fixture.args.opencode_base_url = Some("https://models.example.com/v1".into());
    fixture.args.opencode_models = Some(r#"["small-model","large-model"]"#.into());
    let inputs = sources(&fixture.args, |name| match name {
        "GATEHOUSE_DEV_OPENCODE_API_KEY" => Some("mock-compatible-key".into()),
        "GATEHOUSE_DEV_OPENCODE_ZEN_API_KEY" => Some("mock-zen-key".into()),
        "OPENCODE_API_KEY" => Some("legacy-key-must-not-win".into()),
        _ => None,
    })
    .unwrap();
    assert_eq!(inputs.len(), 2);
    assert_eq!(inputs[0].value().unwrap().as_str(), "mock-compatible-key");
    assert_eq!(inputs[1].value().unwrap().as_str(), "mock-zen-key");
    provision(&fixture.client, &fixture.args, inputs)
        .await
        .unwrap();
    let providers = fixture
        .client
        .request(Method::GET, "/api/v1/providers", None)
        .await
        .unwrap();
    let compatible = providers
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["value"]["id"] == "development-opencode-compatible")
        .unwrap();
    assert_eq!(
        compatible["value"]["endpoints"],
        json!([{"protocol":"open_ai_chat_completions","url":"https://models.example.com/v1"}])
    );
    assert_eq!(
        compatible["value"]["models"],
        json!([{"id":"small-model","label":"small-model"},{"id":"large-model","label":"large-model"}])
    );
    let credentials = fixture
        .client
        .request(Method::GET, "/api/v1/credentials", None)
        .await
        .unwrap();
    assert_eq!(credentials.as_array().unwrap().len(), 2);
    for credential in credentials.as_array().unwrap() {
        let metadata = &credential["metadata"];
        assert_eq!(metadata["allowed_harnesses"], json!(["open_code"]));
        assert_eq!(
            metadata["ai"]["kind"],
            if metadata["ai"]["provider_id"] == "development-opencode-compatible" {
                "api_key"
            } else {
                "open_code_zen"
            }
        );
    }
    let accounts = fixture
        .client
        .request(Method::GET, "/api/v1/provider-accounts", None)
        .await
        .unwrap();
    assert_eq!(accounts.as_array().unwrap().len(), 2);
    assert!(
        accounts
            .as_array()
            .unwrap()
            .iter()
            .all(|row| row["value"]["enabled"] == true)
    );
}

#[test]
fn custom_opencode_inputs_reject_ambiguity_and_keep_legacy_routing() {
    let mut args = BootstrapArgs {
        profile: "local-development".into(),
        claude_auth_file: None,
        codex_auth_file: None,
        opencode_base_url: None,
        opencode_models: None,
    };
    assert!(
        sources(&args, |name| (name == "GATEHOUSE_DEV_OPENCODE_API_KEY")
            .then(|| "mock-key".into()))
        .is_err()
    );
    let legacy = |name: &str| (name == "OPENCODE_API_KEY").then(|| "mock-legacy-key".into());
    let zen = sources(&args, legacy).unwrap();
    assert_eq!(zen.len(), 1);
    assert_eq!(zen[0].kind, "open_code_zen");
    args.opencode_base_url = Some("https://models.example.com/v1".into());
    for models in [None, Some(""), Some("[]")] {
        args.opencode_models = models.map(str::to_owned);
        let error = sources(&args, legacy)
            .err()
            .expect("custom endpoints need configured models");
        assert!(error.to_string().contains("COMPOSE_OPENCODE_MODELS"));
        assert!(!error.to_string().contains("mock-legacy-key"));
    }
    args.opencode_models = Some(r#"["small-model"]"#.into());
    let compatible = sources(&args, legacy).unwrap();
    assert_eq!(compatible.len(), 1);
    assert_eq!(compatible[0].kind, "open_ai_api");
    assert_eq!(compatible[0].environment, "OPENAI_API_KEY");
    assert!(sources(&args, |_| None).is_err());
    for models in ["model-a,model-b", "{}", "[1]", r#"["x","x"]"#, r#"[""]"#] {
        args.opencode_models = Some(models.into());
        assert!(sources(&args, legacy).is_err(), "{models}");
    }
    args.opencode_models = Some(r#"["small-model"]"#.into());
    args.opencode_base_url = Some("https://user:secret@models.example.com/v1".into());
    assert!(sources(&args, legacy).is_err());
}

fn bootstrap_secret(key: &str) -> Option<String> {
    matches!(
        key,
        "ANTHROPIC_API_KEY"
            | "OPENAI_API_KEY"
            | "CODEX_API_KEY"
            | "OPENCODE_API_KEY"
            | "LITELLM_API_KEY"
    )
    .then(|| "mock-bootstrap-secret".to_owned())
}

#[test]
fn native_snapshot_diagnostics_report_age_without_token_material() {
    use super::native_auth::{Diagnostic, inspect};
    let value = r#"{"claudeAiOauth":{"accessToken":"private-access","refreshToken":"private-refresh","expiresAt":1000}}"#;
    let state = inspect(value, 2000).unwrap();
    assert_eq!(
        state,
        Diagnostic {
            expires_at_unix_ms: Some(1000),
            is_access_token_expired: Some(true),
            has_refresh_token: true
        }
    );
    assert!(!format!("{state:?}").contains("private"));
    assert_eq!(
        inspect(value, 999).unwrap().is_access_token_expired,
        Some(false)
    );
    let missing = inspect(r#"{"claudeAiOauth":{"accessToken":"private"}}"#, 2000).unwrap();
    assert_eq!(
        missing,
        Diagnostic {
            expires_at_unix_ms: None,
            is_access_token_expired: None,
            has_refresh_token: false
        }
    );
    assert!(inspect("not-json-private", 2000).is_none());
}
