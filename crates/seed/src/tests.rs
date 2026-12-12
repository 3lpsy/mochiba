use crate::{SeedError, SeedFile, apply};
use gatehouse_wire::{ActorId, ProfileId};
use mochiba_accounts::OidcAccounts as _;
use mochiba_providers::access;
use mochiba_state::{Gatehouse, Principal};
use std::{os::unix::fs::PermissionsExt, path::Path, sync::Arc};

const ISSUER: &str = "https://id.example.invalid";

fn seed(profile: ProfileId, admin: ActorId, directory: &Path, url: &str) -> String {
    format!(
        r#"
[oidc_link]
issuer = "{ISSUER}"
subject_file = "{subject}"

[[profiles]]
id = "{profile}"
name = "default"
harnesses = ["claude", "codex"]
workspace_roots = ["/workspace"]
execution = {{ type = "firemage" }}
runtime = {{}}
enabled = true
max_sessions = 4
allowed_actions = ["start", "observe", "send_input", "terminate"]
approval_policies = ["on_request"]

[[providers]]
id = "gateway"
label = "Model gateway"
kind = "open_ai_api"
enabled = true
models = [{{ id = "example-model", label = "Example model" }}]
endpoints = [
  {{ protocol = "anthropic_messages", url = "{url}/anthropic" }},
  {{ protocol = "open_ai_responses", url = "{url}/v1" }},
]

[[credentials]]
id = "gateway-key"
label = "Model gateway key"
value_file = "{value}"
ai = {{ provider_id = "gateway", kind = "api_key" }}
allowed_profiles = ["{profile}"]
allowed_harnesses = ["claude", "codex"]
allowed_environment_names = ["ANTHROPIC_API_KEY", "OPENAI_API_KEY"]
allowed_deliveries = [{{ purpose = "harness_environment", recipient = "provider" }}]
grants = [{{ subject = {{ type = "user", id = "{admin}" }}, is_active = true }}]

[[accounts]]
id = "gateway"
label = "Model gateway"
provider_id = "gateway"
credential_id = "gateway-key"
allowed_profiles = ["{profile}"]
"#,
        subject = directory.join("subject").display(),
        value = directory.join("key").display(),
    )
}

struct Fixture {
    directory: tempfile::TempDir,
    server: Gatehouse,
    admin: Principal,
    profile: ProfileId,
}

impl Fixture {
    async fn new() -> Self {
        let (directory, server, admin, _) = mochiba_testkit::fixture().await;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let vault =
            gatehouse_vault::Vault::open(server.store.clone(), &directory.path().join("vault.key"))
                .await
                .unwrap();
        std::fs::write(directory.path().join("subject"), "subject-one\n").unwrap();
        std::fs::write(directory.path().join("key"), "invented-key-one\n").unwrap();
        Self {
            server: server.with_vault(Arc::new(vault)),
            directory,
            admin,
            profile: ProfileId::new(),
        }
    }

    async fn apply(&self, url: &str) -> Result<crate::Outcome, SeedError> {
        let path = self.directory.path().join("seed.toml");
        let text = seed(
            self.profile,
            self.admin.actor_id,
            self.directory.path(),
            url,
        );
        std::fs::write(&path, text).unwrap();
        apply(&self.server, self.admin.actor_id, &path).await
    }

    async fn credential_version(&self) -> u64 {
        let vault = self.server.vault().unwrap();
        vault
            .get(access(&self.admin), "gateway-key")
            .await
            .unwrap()
            .version
    }
}

#[test]
fn file_rejects_unknown_fields_and_ambiguous_subjects() {
    assert!(SeedFile::parse("").is_ok());
    for text in [
        "[oidc_link]\nissuer = \"https://id.example.invalid\"\nemail = \"a@example.invalid\"\n",
        "[oidc_link]\nissuer = \"https://id.example.invalid\"\n",
        "[oidc_link]\nissuer = \"https://id.example.invalid\"\nsubject = \"a\"\nsubject_file = \"/a\"\n",
        "[[accounts]]\nid = \"a\"\nlabel = \"A\"\nprovider_id = \"p\"\ncredential_id = \"c\"\nallowed_profiles = []\nowner = { type = \"server\" }\n",
        "[[credentials]]\nid = \"a\"\nvalue = \"secret\"\n",
    ] {
        assert!(SeedFile::parse(text).is_err(), "{text}");
    }
}

#[tokio::test]
async fn apply_is_idempotent_and_links_the_administrator() {
    let fixture = Fixture::new().await;
    let first = fixture
        .apply("https://gateway.example.invalid")
        .await
        .unwrap();
    assert_eq!((first.changed, first.unchanged), (5, 0));
    let version = fixture.credential_version().await;
    let linked = fixture
        .server
        .oidc_link(&fixture.admin, ISSUER, "subject-one")
        .await
        .unwrap();
    assert_eq!(linked, Some(fixture.admin.actor_id));

    let second = fixture
        .apply("https://gateway.example.invalid")
        .await
        .unwrap();
    assert_eq!((second.changed, second.unchanged), (0, 5));
    assert_eq!(fixture.credential_version().await, version);

    std::fs::write(fixture.directory.path().join("key"), "invented-key-two").unwrap();
    let third = fixture
        .apply("https://gateway.example.invalid")
        .await
        .unwrap();
    assert_eq!((third.changed, third.unchanged), (1, 4));
    assert_eq!(fixture.credential_version().await, version + 1);
}

#[tokio::test]
async fn a_forbidden_change_fails_without_naming_a_secret() {
    let fixture = Fixture::new().await;
    fixture
        .apply("https://gateway.example.invalid")
        .await
        .unwrap();
    let error = fixture
        .apply("https://other.example.invalid")
        .await
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("provider gateway:"), "{error}");
    assert!(!error.contains("invented-key"));
}

#[tokio::test]
async fn an_actor_who_is_not_an_administrator_stops_the_seed() {
    let fixture = Fixture::new().await;
    let stranger = ActorId::new();
    let path = fixture.directory.path().join("seed.toml");
    std::fs::write(&path, "# nothing declared\n").unwrap();
    assert!(matches!(
        apply(&fixture.server, stranger, &path).await,
        Err(SeedError::Administrator)
    ));
}

#[tokio::test]
async fn a_credential_may_precede_its_first_profile_but_an_account_may_not() {
    let fixture = Fixture::new().await;
    let path = fixture.directory.path().join("seed.toml");
    let text = format!(
        r#"
[[providers]]
id = "gateway"
label = "Model gateway"
kind = "open_ai_api"
enabled = true
models = []
endpoints = [{{ protocol = "open_ai_chat_completions", url = "https://gateway.example.invalid/v1" }}]

[[credentials]]
id = "gateway-key"
label = "Model gateway key"
value_file = "{value}"
ai = {{ provider_id = "gateway", kind = "api_key" }}
allowed_profiles = []
allowed_harnesses = ["open_code"]
allowed_environment_names = ["OPENAI_API_KEY"]
allowed_deliveries = [{{ purpose = "harness_environment", recipient = "provider" }}]
"#,
        value = fixture.directory.path().join("key").display(),
    );
    std::fs::write(&path, &text).unwrap();
    let outcome = apply(&fixture.server, fixture.admin.actor_id, &path)
        .await
        .unwrap();
    assert_eq!(outcome.changed, 2);

    let account = "\n[[accounts]]\nid = \"gateway\"\nlabel = \"Model gateway\"\nprovider_id = \"gateway\"\ncredential_id = \"gateway-key\"\nallowed_profiles = []\n";
    std::fs::write(&path, format!("{text}{account}")).unwrap();
    let error = apply(&fixture.server, fixture.admin.actor_id, &path)
        .await
        .unwrap_err();
    assert!(error.to_string().starts_with("account gateway:"), "{error}");
}

const SERVICE: &str = "019b0000-0000-7000-8000-0000000000cc";

fn service_seed(directory: &Path, enabled: bool) -> String {
    format!(
        r#"
[[users]]
id = "{SERVICE}"
username = "terraform"
is_admin = true
enabled = {enabled}

[[api_tokens]]
user_id = "{SERVICE}"
value_file = "{value}"
"#,
        value = directory.join("service-token").display(),
    )
}

async fn apply_service(fixture: &Fixture, secret: &str, enabled: bool) -> crate::Outcome {
    let directory = fixture.directory.path();
    std::fs::write(directory.join("service-token"), format!("{secret}\n")).unwrap();
    let path = directory.join("seed.toml");
    std::fs::write(&path, service_seed(directory, enabled)).unwrap();
    apply(&fixture.server, fixture.admin.actor_id, &path)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_service_token_outlives_api_tokens_rotates_exactly_and_stays_revoked() {
    use mochiba_accounts::{IssueToken, prelude::*};
    let fixture = Fixture::new().await;
    let server = &fixture.server;
    let first = "s".repeat(48);
    assert_eq!(apply_service(&fixture, &first, true).await.changed, 2);
    let principal = server.authenticate(&first).await.unwrap();
    assert!(principal.is_admin);
    assert_eq!(principal.actor_id.to_string(), SERVICE);

    let page = server.api_tokens(&principal, None, 10).await.unwrap();
    assert_eq!(page.items.len(), 1);
    assert!(page.items[0].is_service && page.items[0].expires_at.is_none());
    assert!(!serde_json::to_string(&page).unwrap().contains(&first));

    // Children of a service token keep the 31-day cap of every token minted over HTTP.
    let child = |days: u64| IssueToken {
        principal: principal.clone(),
        expires_at: mochiba_state::now() + days * 86_400,
    };
    assert!(
        server
            .issue_delegated_token(&first, child(40), false)
            .await
            .is_err()
    );
    assert!(
        server
            .issue_delegated_token(&first, child(30), false)
            .await
            .is_ok()
    );

    assert_eq!(apply_service(&fixture, &first, true).await.changed, 0);
    let second = "t".repeat(48);
    assert_eq!(apply_service(&fixture, &second, true).await.changed, 1);
    assert!(
        server.authenticate(&first).await.is_err(),
        "rotation revokes the old value"
    );
    let principal = server.authenticate(&second).await.unwrap();

    let id = mochiba_state::digest(second.as_bytes());
    server.revoke_token(&principal, &id).await.unwrap();
    assert_eq!(apply_service(&fixture, &second, true).await.changed, 0);
    assert!(
        server.authenticate(&second).await.is_err(),
        "a revoked value stays revoked"
    );

    let path = fixture.directory.path().join("seed.toml");
    std::fs::write(fixture.directory.path().join("service-token"), &first).unwrap();
    let error = apply(server, fixture.admin.actor_id, &path)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("api_token "), "{error}");
    assert!(!error.contains(&first), "{error}");

    let third = "u".repeat(48);
    apply_service(&fixture, &third, true).await;
    assert!(server.authenticate(&third).await.is_ok());
    assert_eq!(apply_service(&fixture, &third, false).await.changed, 1);
    assert!(
        server.authenticate(&third).await.is_err(),
        "a disabled user's token is refused"
    );
}

#[test]
fn a_token_for_an_undeclared_user_stops_the_seed() {
    let text =
        format!("[[api_tokens]]\nuser_id = \"{SERVICE}\"\nvalue_file = \"/run/secrets/token\"\n");
    let error = SeedFile::parse(&text).unwrap_err().to_string();
    assert!(
        error.contains(SERVICE) && error.contains("[[users]]"),
        "{error}"
    );
}

#[tokio::test]
async fn a_short_token_value_is_refused_before_any_write() {
    let fixture = Fixture::new().await;
    let directory = fixture.directory.path();
    std::fs::write(directory.join("service-token"), "short-value").unwrap();
    let path = directory.join("seed.toml");
    std::fs::write(&path, service_seed(directory, true)).unwrap();
    let error = apply(&fixture.server, fixture.admin.actor_id, &path)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("32 to 256"), "{error}");
    assert!(!error.contains("short-value"));
    let users = fixture.server.store.get("users", SERVICE).await.unwrap();
    assert!(
        users.is_none(),
        "nothing is written before every file is read"
    );
}
