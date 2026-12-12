use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};

use axum::{
    Router,
    body::Body,
    http::{HeaderMap, Request, StatusCode},
    routing::get,
};
use gatehouse_vault::{Access, CredentialAuditQuery, CredentialMetadata, Delivery, UseGrant};
use gatehouse_wire::{
    ActorId, ApprovalPolicy, AssetFetchStatus, AssetKind, AssetPlacement, AssetRefreshPolicy,
    CachedSkill, CommandId, CredentialOwner, CredentialPurpose, CredentialSubject, ExecutionTarget,
    GitCredentialBinding, GitCredentialKind, HarnessKind, HarnessOptions, MAX_ASSET_BYTES,
    RemoteAssetBlobQuery, SessionId, SessionIdentity, SkillDefinition, SkillSource,
    StartSessionEnvelope, StartSessionRequest,
};
use http_body_util::BodyExt;
use mochiba_accounts::UserAccounts as _;
use mochiba_enrollment::{EnrollmentService as _, MintEnrollment};
use mochiba_sessions::{
    RevocationTrigger, SessionAdmission as _, SessionPolicy as _, SessionRevocation as _,
};
use mochiba_skills::SkillService as _;
use mochiba_state::{RemoteAssetFetchPolicy, ServerError, SessionRecord, service::digest};
use orch_control::{
    ControlLoop, ControlLoopConfig, EnrollmentOptions, GrpcConnector, Heartbeat, IdentityConnector,
    RemoteAssetSourceFactory, RemoteCredentialBroker, ServerMessage, SpoolIdentity,
};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_runtime::{BackendKind, SecretString};
use orch_testkit::{ScriptedBackend, StubDriver};
use tokio::net::TcpListener;
use tokio::sync::RwLock;
use tower::ServiceExt as _;

use crate::support::{Fixture, receive};

fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (path, content) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, path, *content).unwrap();
    }
    let bytes = tar.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, &bytes).unwrap();
    encoder.finish().unwrap()
}

struct MockUpstream {
    base: String,
    payloads: Arc<RwLock<BTreeMap<String, Vec<u8>>>>,
    fail: Arc<AtomicBool>,
    required_bearer: Arc<RwLock<Option<String>>>,
    hits: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for MockUpstream {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl MockUpstream {
    async fn start() -> Self {
        let payloads: Arc<RwLock<BTreeMap<String, Vec<u8>>>> = Arc::default();
        let fail = Arc::new(AtomicBool::new(false));
        let required_bearer: Arc<RwLock<Option<String>>> = Arc::default();
        let hits = Arc::new(AtomicUsize::new(0));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let p = Arc::clone(&payloads);
        let f = Arc::clone(&fail);
        let b = Arc::clone(&required_bearer);
        let h = Arc::clone(&hits);
        let app = Router::new().route(
            "/{*path}",
            get(
                move |axum::extract::Path(path): axum::extract::Path<String>,
                      headers: HeaderMap| {
                    let p = Arc::clone(&p);
                    let f = Arc::clone(&f);
                    let b = Arc::clone(&b);
                    let h = Arc::clone(&h);
                    async move {
                        h.fetch_add(1, Ordering::SeqCst);
                        if f.load(Ordering::SeqCst) {
                            return (StatusCode::INTERNAL_SERVER_ERROR, Vec::new());
                        }
                        if let Some(expected) = b.read().await.as_deref() {
                            let expected_header = format!("Bearer {expected}");
                            if headers.get("authorization").and_then(|v| v.to_str().ok())
                                != Some(expected_header.as_str())
                            {
                                return (StatusCode::UNAUTHORIZED, Vec::new());
                            }
                        }
                        match p.read().await.get(&path) {
                            Some(bytes) => (StatusCode::OK, bytes.clone()),
                            None => (StatusCode::NOT_FOUND, Vec::new()),
                        }
                    }
                },
            ),
        );
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Self {
            base: format!("http://{addr}"),
            payloads,
            fail,
            required_bearer,
            hits,
            task,
        }
    }

    async fn set(&self, path: &str, bytes: impl Into<Vec<u8>>) {
        self.payloads
            .write()
            .await
            .insert(path.to_owned(), bytes.into());
    }

    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base)
    }
}

async fn create_asset_secret(
    fixture: &Fixture,
    cred_id: &str,
    recipient: &str,
    token: &str,
    grant_to: Option<ActorId>,
) {
    let admin_access = Access {
        actor_id: fixture.admin.actor_id,
        is_admin: true,
    };
    let metadata = CredentialMetadata {
        id: cred_id.into(),
        label: format!("Asset secret {cred_id}"),
        owner: CredentialOwner::Server,
        is_active: true,
        allowed_profiles: vec![fixture.profile.id],
        allowed_harnesses: vec![HarnessKind::Claude],
        allowed_environment_names: vec!["ASSET_AUTH".into()],
        allowed_deliveries: vec![Delivery {
            purpose: CredentialPurpose::AssetFetch,
            recipient: recipient.into(),
        }],
        ai: None,
        git: None,
    };
    let created = fixture
        .vault
        .put(admin_access, metadata, SecretString::new(token), None)
        .await
        .unwrap();
    if let Some(actor) = grant_to {
        fixture
            .vault
            .grant(
                admin_access,
                cred_id,
                UseGrant {
                    subject: CredentialSubject::User(actor),
                    is_active: true,
                    expires_at_unix_seconds: None,
                },
                created.revision,
            )
            .await
            .unwrap();
    }
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn manual_pin_full_1mib_chunked_storage_refetch_and_http_routes() {
    let mut fixture = Fixture::new().await;
    fixture.server = fixture
        .server
        .clone()
        .with_remote_asset_policy(RemoteAssetFetchPolicy::for_local_http_test());
    let upstream = MockUpstream::start().await;
    // Full MAX_ASSET_BYTES (1 MiB) payload verifies 2-chunk "asset_blobs" storage.
    let v1 = vec![b'A'; MAX_ASSET_BYTES];
    let v1_sha = digest(&v1);
    let v2 = b"# Updated v2 skill".to_vec();
    let v2_sha = digest(&v2);
    upstream.set("big.md", v1.clone()).await;

    let def = SkillDefinition::new_skill(
        "big-skill",
        "Big Skill",
        SkillSource::Url {
            url: upstream.url("big.md"),
        },
        true,
    );
    let saved = fixture
        .server
        .put_skill(&fixture.admin, None, def.clone())
        .await
        .unwrap();
    assert_eq!(saved.value.sha256, v1_sha);
    assert!(saved.value.files.is_empty());
    assert!(saved.value.is_content_truncated);
    assert_eq!(
        saved.value.file_digests["SKILL.md"].size_bytes,
        MAX_ASSET_BYTES as u64
    );
    assert_eq!(saved.value.last_fetch_status, AssetFetchStatus::Ok);
    assert_eq!(
        mochiba_skills::blobs::load_blob(&fixture.server.store, &v1_sha)
            .await
            .unwrap()
            .unwrap(),
        v1
    );

    // Edit cache re-validation: changing expected_sha256 to a mismatch fails closed.
    let mut bad_pin = def.clone();
    bad_pin.expected_sha256 = Some("0".repeat(64));
    assert!(matches!(
        fixture
            .server
            .put_skill(&fixture.admin, Some(saved.revision), bad_pin)
            .await,
        Err(ServerError::Invalid)
    ));

    // Attach to profile, mutate upstream to v2, verify manual policy still pins v1.
    let mut profile = fixture.profile.clone();
    profile.skill_ids.insert("big-skill".into());
    let prof_rev = fixture
        .server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture
        .server
        .put_profile(&fixture.admin, Some(prof_rev), profile)
        .await
        .unwrap();
    upstream.set("big.md", v2.clone()).await;

    let runner = fixture.enroll("pin-runner").await;
    let mut stream = runner.connect(0).await;
    let start = fixture.start();
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    let Some(ServerMessage::Start { remote_assets, .. }) = receive(stream.as_mut()).await.unwrap()
    else {
        panic!("expected Start assignment");
    };
    assert_eq!(remote_assets.len(), 1);
    assert_eq!(remote_assets[0].sha256, v1_sha);

    // Manual refetch updates digest to v2 via HTTP POST /api/v1/skills/{id}/refetch.
    let app = mochiba_router::router(fixture.server.clone());
    let token = "b".repeat(64);
    let get_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/skills/big-skill")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_resp.status(), StatusCode::OK);

    let refetch_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/skills/big-skill/refetch")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "expected_revision": saved.revision,
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refetch_resp.status(), StatusCode::OK);
    let body = refetch_resp.into_body().collect().await.unwrap().to_bytes();
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(parsed["refreshed"], true);
    assert_eq!(parsed["skill"]["sha256"], v2_sha);
    let rev2 = parsed["revision"].as_u64().unwrap();

    // Failing upstream preserves v2 blobs and records AssetFetchStatus::Failed.
    upstream.fail.store(true, Ordering::SeqCst);
    let fail_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/skills/big-skill/refresh")
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "expected_revision": rev2,
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fail_resp.status(), StatusCode::BAD_GATEWAY);
    let (_, after): (_, CachedSkill) = fixture
        .server
        .document("skills", "big-skill")
        .await
        .unwrap();
    assert_eq!(after.sha256, v2_sha);
    assert!(matches!(
        after.last_fetch_status,
        AssetFetchStatus::Failed { ref code, .. } if code == "http_error"
    ));
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn on_attach_preflight_auth_offline_profile_plugin_governance_and_retry() {
    let mut fixture = Fixture::new().await;
    fixture.server = fixture
        .server
        .clone()
        .with_remote_asset_policy(RemoteAssetFetchPolicy::for_local_http_test());
    let upstream = MockUpstream::start().await;
    upstream.set("attach.md", b"# Attach v1").await;
    upstream.set("lint.js", b"console.log('v1');").await;

    // 1. Add OnAttach skill.
    let mut on_attach_def = SkillDefinition::new_skill(
        "attach-skill",
        "Attach Skill",
        SkillSource::Url {
            url: upstream.url("attach.md"),
        },
        true,
    );
    on_attach_def.refresh_policy = AssetRefreshPolicy::OnAttach;
    fixture
        .server
        .put_skill(&fixture.admin, None, on_attach_def)
        .await
        .unwrap();

    // 2. Add Inline non-skill asset in Home placement to verify ensure_retry.
    let inline_cmd = SkillDefinition {
        id: "inline-cmd".into(),
        name: "Inline Command".into(),
        source: SkillSource::Inline {
            content: "# check".into(),
        },
        enabled: true,
        kind: AssetKind::Command,
        placement: AssetPlacement::Home,
        target: Some("commands/inline.md".into()),
        refresh_policy: AssetRefreshPolicy::Manual,
        credential_id: None,
        expected_sha256: None,
        is_approved: false,
    };
    fixture
        .server
        .put_skill(&fixture.admin, None, inline_cmd)
        .await
        .unwrap();

    // 3. Offline put_profile must NOT hit upstream even when upstream is failing!
    upstream.fail.store(true, Ordering::SeqCst);
    let hits_before = upstream.hits.load(Ordering::SeqCst);
    let mut profile = fixture.profile.clone();
    profile.skill_ids.insert("attach-skill".into());
    profile.skill_ids.insert("inline-cmd".into());
    let prof_rev = fixture
        .server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture
        .server
        .put_profile(&fixture.admin, Some(prof_rev), profile.clone())
        .await
        .unwrap();
    assert_eq!(upstream.hits.load(Ordering::SeqCst), hits_before);

    // 4. Unauthorized caller cannot trigger outbound fetches during start_configured.
    let unauthorized_user = mochiba_state::Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    let mut unauth_start = fixture.start();
    unauth_start.actor_id = unauthorized_user.actor_id;
    unauth_start.request.owner_id = unauthorized_user.actor_id;
    assert!(matches!(
        fixture
            .server
            .start_session(&unauthorized_user, "missing", unauth_start)
            .await,
        Err(ServerError::Forbidden)
    ));
    assert_eq!(upstream.hits.load(Ordering::SeqCst), hits_before);

    // 5. Authorized attach when upstream fails -> AssetRefreshFailed + status recorded.
    let runner = fixture.enroll("attach-runner").await;
    let mut stream = runner.connect(0).await;
    assert!(matches!(
        fixture
            .server
            .start_session(&fixture.admin, &runner.id, fixture.start())
            .await,
        Err(ServerError::AssetRefreshFailed)
    ));
    let (_, failed_skill): (_, CachedSkill) = fixture
        .server
        .document("skills", "attach-skill")
        .await
        .unwrap();
    assert!(matches!(
        failed_skill.last_fetch_status,
        AssetFetchStatus::Failed { .. }
    ));

    // 6. Upstream recovers with v2 -> attach fetches v2 automatically, and retry succeeds!
    upstream.fail.store(false, Ordering::SeqCst);
    let v2 = b"# Attach v2";
    let v2_sha = digest(v2);
    upstream.set("attach.md", v2.to_vec()).await;
    let start_env = fixture.start();
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start_env.clone())
        .await
        .unwrap();
    let Some(ServerMessage::Start { remote_assets, .. }) = receive(stream.as_mut()).await.unwrap()
    else {
        panic!("expected Start assignment");
    };
    assert_eq!(remote_assets[0].sha256, v2_sha);
    // Retrying same session with inline Home catalog asset succeeds cleanly via ensure_retry.
    let hits_after = upstream.hits.load(Ordering::SeqCst);
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start_env)
        .await
        .unwrap();
    assert_eq!(upstream.hits.load(Ordering::SeqCst), hits_after);

    // 7. Plugin governance: unapproved rejected; manual plugin change requires approve_plugin_change.
    let mut plugin = SkillDefinition {
        id: "lint-plugin".into(),
        name: "Lint Plugin".into(),
        source: SkillSource::Url {
            url: upstream.url("lint.js"),
        },
        enabled: true,
        kind: AssetKind::Plugin,
        placement: AssetPlacement::Home,
        target: Some("plugins/lint.js".into()),
        refresh_policy: AssetRefreshPolicy::Manual,
        credential_id: None,
        expected_sha256: None,
        is_approved: false,
    };
    assert!(matches!(
        fixture
            .server
            .put_skill(&fixture.admin, None, plugin.clone())
            .await,
        Err(ServerError::Invalid)
    ));
    plugin.is_approved = true;
    let saved_plugin = fixture
        .server
        .put_skill(&fixture.admin, None, plugin)
        .await
        .unwrap();
    upstream.set("lint.js", b"console.log('v2');").await;
    assert!(matches!(
        fixture
            .server
            .refetch_skill(&fixture.admin, "lint-plugin", saved_plugin.revision, false)
            .await,
        Err(ServerError::Conflict)
    ));
    let approved = fixture
        .server
        .refetch_skill(&fixture.admin, "lint-plugin", saved_plugin.revision, true)
        .await
        .unwrap();
    assert_eq!(approved.value.sha256, digest(b"console.log('v2');"));
}

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn end_to_end_mtls_remote_asset_delivery_dedup_audit_and_revocation() {
    let mut fixture = Fixture::new().await;
    fixture.server = fixture
        .server
        .clone()
        .with_remote_asset_policy(RemoteAssetFetchPolicy::for_local_http_test());
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let homes = temp.path().join("homes");
    let worker_dir = temp.path().join("worker");
    std::fs::create_dir(&worker_dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&worker_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    // Update profile workspace_roots to include our temp workspace.
    let mut profile = fixture.profile.clone();
    profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    let prof_rev = fixture
        .server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture
        .server
        .put_profile(&fixture.admin, Some(prof_rev), profile.clone())
        .await
        .unwrap();
    fixture.profile = profile;

    // Spin up mocked remote upstream requiring Bearer auth.
    let upstream = MockUpstream::start().await;
    *upstream.required_bearer.write().await = Some("secret-asset-token".into());
    let skill_bytes = b"# Remote Audit Skill";
    let bundle_bytes = build_tar_gz(&[
        ("bundle/a.txt", b"file-a"),
        ("bundle/b.txt", b"file-b"),
        ("bundle/c.txt", b"file-c"),
    ]);
    let agents_bytes = b"# Workspace Instructions";
    let cmd_bytes = b"# Check Command";
    let plugin_bytes = b"export default () => 1;";
    upstream.set("audit/SKILL.md", skill_bytes.to_vec()).await;
    upstream.set("home-bundle.tar.gz", bundle_bytes).await;
    upstream.set("AGENTS.md", agents_bytes.to_vec()).await;
    upstream.set("check.md", cmd_bytes.to_vec()).await;
    upstream.set("lint.js", plugin_bytes.to_vec()).await;

    // Create scoped SecretKind::Asset credentials for authenticated assets (granted to admin).
    create_asset_secret(
        &fixture,
        "cred-bundle",
        "home-bundle",
        "secret-asset-token",
        Some(fixture.admin.actor_id),
    )
    .await;
    create_asset_secret(
        &fixture,
        "cred-plugin",
        "lint-plugin",
        "secret-asset-token",
        Some(fixture.admin.actor_id),
    )
    .await;
    create_asset_secret(
        &fixture,
        "cred-skill",
        "audit-skill",
        "secret-asset-token",
        Some(fixture.admin.actor_id),
    )
    .await;
    create_asset_secret(
        &fixture,
        "cred-agents",
        "workspace-agents",
        "secret-asset-token",
        Some(fixture.admin.actor_id),
    )
    .await;
    create_asset_secret(
        &fixture,
        "cred-cmd",
        "home-cmd",
        "secret-asset-token",
        Some(fixture.admin.actor_id),
    )
    .await;

    // Wrong recipient credential must be rejected fail-closed.
    let mut wrong_cred = SkillDefinition::new_skill(
        "audit-skill",
        "Audit Skill",
        SkillSource::Url {
            url: upstream.url("audit/SKILL.md"),
        },
        true,
    );
    wrong_cred.credential_id = Some("cred-bundle".into());
    assert!(matches!(
        fixture
            .server
            .put_skill(&fixture.admin, None, wrong_cred)
            .await,
        Err(ServerError::Forbidden)
    ));

    // Save all 5 remote assets cleanly.
    let mut audit_skill = SkillDefinition::new_skill(
        "audit-skill",
        "Audit Skill",
        SkillSource::Url {
            url: upstream.url("audit/SKILL.md"),
        },
        true,
    );
    audit_skill.credential_id = Some("cred-skill".into());
    fixture
        .server
        .put_skill(&fixture.admin, None, audit_skill)
        .await
        .unwrap();

    let home_bundle = SkillDefinition {
        id: "home-bundle".into(),
        name: "Home Bundle".into(),
        source: SkillSource::Archive {
            url: upstream.url("home-bundle.tar.gz"),
            path: String::new(),
        },
        enabled: true,
        kind: AssetKind::Configuration,
        placement: AssetPlacement::Home,
        target: Some("cfg".into()),
        refresh_policy: AssetRefreshPolicy::Manual,
        credential_id: Some("cred-bundle".into()),
        expected_sha256: None,
        is_approved: false,
    };
    fixture
        .server
        .put_skill(&fixture.admin, None, home_bundle)
        .await
        .unwrap();

    let workspace_agents = SkillDefinition {
        id: "workspace-agents".into(),
        name: "Workspace Agents".into(),
        source: SkillSource::Url {
            url: upstream.url("AGENTS.md"),
        },
        enabled: true,
        kind: AssetKind::Instruction,
        placement: AssetPlacement::Workspace,
        target: Some("AGENTS.md".into()),
        refresh_policy: AssetRefreshPolicy::Manual,
        credential_id: Some("cred-agents".into()),
        expected_sha256: None,
        is_approved: false,
    };
    fixture
        .server
        .put_skill(&fixture.admin, None, workspace_agents)
        .await
        .unwrap();

    let home_cmd = SkillDefinition {
        id: "home-cmd".into(),
        name: "Home Command".into(),
        source: SkillSource::Url {
            url: upstream.url("check.md"),
        },
        enabled: true,
        kind: AssetKind::Command,
        placement: AssetPlacement::Home,
        target: Some("commands/check.md".into()),
        refresh_policy: AssetRefreshPolicy::Manual,
        credential_id: Some("cred-cmd".into()),
        expected_sha256: None,
        is_approved: false,
    };
    fixture
        .server
        .put_skill(&fixture.admin, None, home_cmd)
        .await
        .unwrap();

    let lint_plugin = SkillDefinition {
        id: "lint-plugin".into(),
        name: "Lint Plugin".into(),
        source: SkillSource::Url {
            url: upstream.url("lint.js"),
        },
        enabled: true,
        kind: AssetKind::Plugin,
        placement: AssetPlacement::Home,
        target: Some("plugins/lint.js".into()),
        refresh_policy: AssetRefreshPolicy::Manual,
        credential_id: Some("cred-plugin".into()),
        expected_sha256: None,
        is_approved: true,
    };
    fixture
        .server
        .put_skill(&fixture.admin, None, lint_plugin)
        .await
        .unwrap();

    // Attach all 5 remote assets to profile.
    let mut profile = fixture.profile.clone();
    profile.skill_ids = [
        "audit-skill".into(),
        "home-bundle".into(),
        "workspace-agents".into(),
        "home-cmd".into(),
        "lint-plugin".into(),
    ]
    .into();
    let prof_rev = fixture
        .server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture
        .server
        .put_profile(&fixture.admin, Some(prof_rev), profile)
        .await
        .unwrap();

    // Enroll real IdentityConnector + ControlLoop + SessionManager (same wiring as daemon/dev worker).
    let bootstrap_token = fixture
        .server
        .mint_enrollment(
            &fixture.admin,
            MintEnrollment {
                machine_name: "e2e-worker".into(),
                profile_id: fixture.profile.id,
                requires_approval: false,
            },
        )
        .await
        .unwrap();
    let identity_dir = worker_dir.join("identity");
    let installed = orch_control::enroll_identity(EnrollmentOptions {
        endpoint: fixture.endpoint.clone(),
        trusted_server_ca_pem: String::from_utf8(fixture.ca.clone()).unwrap(),
        machine_name: "e2e-worker".into(),
        bootstrap_token: gatehouse_identity::EnrollmentToken::parse(bootstrap_token).unwrap(),
        identity_directory: identity_dir.clone(),
        timeout: Duration::from_secs(10),
        poll_interval: Duration::from_millis(100),
    })
    .await
    .unwrap();
    let machine_id = installed.identity.binding.orchestrator_id.to_string();
    let connector = Arc::new(IdentityConnector::new(&identity_dir).unwrap());
    let broker = Arc::new(RemoteCredentialBroker::new(Arc::clone(&connector)));

    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Claude)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([fixture.profile.id])
        .allowed_backends([BackendKind::Local])
        .root_identity(false)
        .build()
        .unwrap();
    let manager = Arc::new(SessionManager::new(policy, drivers, backends, &homes).unwrap());
    let control = ControlLoop::new(
        Arc::clone(&connector) as Arc<dyn orch_control::ControlConnector>,
        Arc::clone(&manager),
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: Some(BackendKind::Local),
                runtime_report: None,
                workspace_git_origins: vec![],
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: BTreeMap::new(),
                orchestrator_id: machine_id.clone(),
                version: "0.3.0".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 4,
            },
            heartbeat_interval: Duration::from_millis(200),
            reconnect_delay: Duration::from_millis(100),
            max_pending_events: 128,
            max_pending_bytes: 1024 * 1024,
        },
    )
    .unwrap()
    .with_spool(
        worker_dir.join("spool"),
        SpoolIdentity {
            orchestrator_id: machine_id.clone(),
            profile_id: fixture.profile.id,
            endpoint: fixture.endpoint.clone(),
        },
    )
    .unwrap()
    .with_credential_broker(broker.clone())
    .with_auth_refresher(broker)
    .with_asset_source(Arc::new(RemoteAssetSourceFactory::new(Arc::clone(
        &connector,
    ))));

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let worker_task = tokio::spawn(async move { control.run(stop_rx).await });

    // Wait for worker heartbeat to register online.
    for _ in 0..50 {
        if fixture.machine(&machine_id).await.last_heartbeat > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let session_id = SessionId::new();
    let envelope = StartSessionEnvelope {
        actor_id: fixture.admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: fixture.admin.actor_id,
            profile_id: fixture.profile.id,
            harness: HarnessKind::Claude,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::Untrusted,
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: fixture.profile.allowed_actions.clone(),
        },
    };
    fixture
        .server
        .start_session(&fixture.admin, &machine_id, envelope)
        .await
        .unwrap();

    // Wait for session to materialize and reach running/ready.
    let session_home = homes.join(session_id.to_string());
    for _ in 0..100 {
        if session_home.join("plugins/lint.js").is_file() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    assert_eq!(
        std::fs::read(session_home.join(".claude/skills/audit-skill/SKILL.md")).unwrap(),
        skill_bytes
    );
    assert_eq!(
        std::fs::read(session_home.join("cfg/bundle/a.txt")).unwrap(),
        b"file-a"
    );
    assert_eq!(
        std::fs::read(session_home.join("cfg/bundle/b.txt")).unwrap(),
        b"file-b"
    );
    assert_eq!(
        std::fs::read(session_home.join("cfg/bundle/c.txt")).unwrap(),
        b"file-c"
    );
    assert_eq!(
        std::fs::read(workspace.join("AGENTS.md")).unwrap(),
        agents_bytes
    );
    assert_eq!(
        std::fs::read(session_home.join("commands/check.md")).unwrap(),
        cmd_bytes
    );
    assert_eq!(
        std::fs::read(session_home.join("plugins/lint.js")).unwrap(),
        plugin_bytes
    );

    // Verify deduplicated single LeaseRedeemed audit entry for the 3-file home-bundle!
    let audit = fixture
        .vault
        .list_audit(
            Access {
                actor_id: fixture.admin.actor_id,
                is_admin: true,
            },
            CredentialAuditQuery {
                limit: Some(100),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let bundle_redeems = audit
        .items
        .iter()
        .filter(|entry| {
            entry.action == gatehouse_wire::CredentialAuditAction::LeaseRedeemed
                && entry.session_id == Some(session_id)
                && entry.detail.contains("credential=cred-bundle")
        })
        .count();
    assert_eq!(bundle_redeems, 1);

    // Verify unauthorized RemoteAssetBlob calls return Unauthorized (PERMISSION_DENIED).
    let grpc = GrpcConnector::new(installed.tls_config()).unwrap();
    let wrong_session_query = RemoteAssetBlobQuery {
        session_id: SessionId::new(),
        source_id: "audit-skill".into(),
        revision: digest(skill_bytes),
        locator: "SKILL.md".into(),
        sha256: digest(skill_bytes),
    };
    assert!(matches!(
        grpc.download_remote_asset(&wrong_session_query).await,
        Err(orch_control::ControlError::Unauthorized)
    ));

    // Mark session.revocation_pending = true -> RemoteAssetBlob must return PERMISSION_DENIED.
    let (doc, mut session_rec): (_, SessionRecord) = fixture
        .server
        .document("sessions", &session_id.to_string())
        .await
        .unwrap();
    session_rec.revocation_pending = true;
    fixture
        .server
        .save(
            "sessions",
            &session_id.to_string(),
            Some(doc.revision),
            &session_rec,
        )
        .await
        .unwrap();
    let revoked_query = RemoteAssetBlobQuery {
        session_id,
        source_id: "audit-skill".into(),
        revision: session_rec.remote_assets[0].revision.clone(),
        locator: "SKILL.md".into(),
        sha256: digest(skill_bytes),
    };
    assert!(matches!(
        grpc.download_remote_asset(&revoked_query).await,
        Err(orch_control::ControlError::Unauthorized)
    ));

    let _ = stop_tx.send(true);
    let _ = worker_task.await;
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn git_credential_is_rejected_and_revoked_grant_fails_closed_at_launch() {
    let mut fixture = Fixture::new().await;
    fixture.server = fixture
        .server
        .clone()
        .with_remote_asset_policy(RemoteAssetFetchPolicy::for_local_http_test());
    let upstream = MockUpstream::start().await;
    *upstream.required_bearer.write().await = Some("revokable-token".into());
    upstream.set("secret.md", b"# Secret Skill").await;

    let admin_access = Access {
        actor_id: fixture.admin.actor_id,
        is_admin: true,
    };
    let repo = "https://github.com/org/repo.git";
    let git_recipient = gatehouse_wire::git_credential_recipient(repo).unwrap();
    fixture
        .vault
        .put(
            admin_access,
            CredentialMetadata {
                id: "git-secret".into(),
                label: "Git secret".into(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![fixture.profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["GIT_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::AssetFetch,
                    recipient: git_recipient,
                }],
                ai: None,
                git: Some(GitCredentialBinding {
                    repository: repo.into(),
                    kind: GitCredentialKind::HttpsToken,
                }),
            },
            SecretString::new(r#"{"kind":"https_token","username":"x","token":"y"}"#),
            None,
        )
        .await
        .unwrap();

    // Git credential cannot be used for a remote catalog asset.
    let mut git_cred_skill = SkillDefinition::new_skill(
        "secret-skill",
        "Secret Skill",
        SkillSource::Url {
            url: upstream.url("secret.md"),
        },
        true,
    );
    git_cred_skill.credential_id = Some("git-secret".into());
    assert!(matches!(
        fixture
            .server
            .put_skill(&fixture.admin, None, git_cred_skill.clone())
            .await,
        Err(ServerError::Forbidden)
    ));

    // Create proper SecretKind::Asset credential and grant to admin.
    create_asset_secret(
        &fixture,
        "revokable-cred",
        "secret-skill",
        "revokable-token",
        Some(fixture.admin.actor_id),
    )
    .await;
    git_cred_skill.credential_id = Some("revokable-cred".into());
    fixture
        .server
        .put_skill(&fixture.admin, None, git_cred_skill)
        .await
        .unwrap();

    let mut profile = fixture.profile.clone();
    profile.skill_ids.insert("secret-skill".into());
    let prof_rev = fixture
        .server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture
        .server
        .put_profile(&fixture.admin, Some(prof_rev), profile)
        .await
        .unwrap();

    let runner = fixture.enroll("revoke-runner").await;
    let mut stream = runner.connect(0).await;
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    let Some(ServerMessage::Start { remote_assets, .. }) = receive(stream.as_mut()).await.unwrap()
    else {
        panic!("expected Start assignment");
    };
    // Orchestrator never receives decryptable upstream Bearer token leases.
    assert!(remote_assets[0].credential.is_none());
    let query = RemoteAssetBlobQuery {
        session_id,
        source_id: remote_assets[0].source_id.clone(),
        revision: remote_assets[0].revision.clone(),
        locator: remote_assets[0].locator.clone(),
        sha256: remote_assets[0].sha256.clone(),
    };

    // Revoke grant between admission and worker launch (without setting revocation_pending).
    let cred_rev = fixture
        .vault
        .get(admin_access, "revokable-cred")
        .await
        .unwrap()
        .revision;
    fixture
        .vault
        .grant(
            admin_access,
            "revokable-cred",
            UseGrant {
                subject: CredentialSubject::User(fixture.admin.actor_id),
                is_active: false,
                expires_at_unix_seconds: None,
            },
            cred_rev,
        )
        .await
        .unwrap();
    // Direct RemoteAssetBlob call fails closed via live Vault check.
    let grpc = GrpcConnector::new(runner.tls).unwrap();
    assert!(matches!(
        grpc.download_remote_asset(&query).await,
        Err(orch_control::ControlError::Unauthorized)
    ));

    // supervise_revocation picks up remote_asset_credential_requests and stops the session.
    let outcome = fixture
        .server
        .supervise_revocation(
            &fixture.admin,
            RevocationTrigger::GrantRevoked {
                credential_id: "revokable-cred",
            },
        )
        .await
        .unwrap();
    assert_eq!(outcome.stopped_sessions, 1);
    let (_, session_rec): (_, SessionRecord) = fixture
        .server
        .document("sessions", &session_id.to_string())
        .await
        .unwrap();
    assert_eq!(session_rec.status, "stopping");
    assert_eq!(
        session_rec.revocation_reason.as_deref(),
        Some("grant_revoked:revokable-cred")
    );
    let terminate = receive(stream.as_mut()).await.unwrap().unwrap();
    assert!(matches!(
        terminate,
        ServerMessage::Command { envelope, .. }
            if envelope.session_id == session_id
                && matches!(envelope.command, gatehouse_wire::HarnessCommand::Terminate)
    ));
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn concurrent_put_skill_during_on_attach_conflicts_failed_edit_succeeds_and_non_admin_403() {
    let mut fixture = Fixture::new().await;
    fixture.server = fixture
        .server
        .clone()
        .with_remote_asset_policy(RemoteAssetFetchPolicy::for_local_http_test());
    let upstream = MockUpstream::start().await;
    *upstream.required_bearer.write().await = Some("edit-token".into());
    upstream.set("v1.md", b"# Version 1").await;
    upstream.set("v2.md", b"# Version 2").await;

    create_asset_secret(
        &fixture,
        "edit-cred",
        "race-skill",
        "edit-token",
        Some(fixture.admin.actor_id),
    )
    .await;
    let mut def = SkillDefinition::new_skill(
        "race-skill",
        "Race Skill",
        SkillSource::Url {
            url: upstream.url("v1.md"),
        },
        true,
    );
    def.refresh_policy = AssetRefreshPolicy::OnAttach;
    def.credential_id = Some("edit-cred".into());
    fixture
        .server
        .put_skill(&fixture.admin, None, def.clone())
        .await
        .unwrap();

    let mut profile = fixture.profile.clone();
    profile.skill_ids.insert("race-skill".into());
    let prof_rev = fixture
        .server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture
        .server
        .put_profile(&fixture.admin, Some(prof_rev), profile.clone())
        .await
        .unwrap();

    // 1. TOCTOU race: prefetch OnAttach, then admin updates URL before admission resolves.
    let prefetched = fixture
        .server
        .fetch_on_attach_assets(&fixture.admin, &profile, HarnessKind::Claude)
        .await
        .unwrap();
    let cur_rev = fixture
        .server
        .store
        .get("skills", "race-skill")
        .await
        .unwrap()
        .unwrap()
        .revision;
    let mut edited = def.clone();
    edited.source = SkillSource::Url {
        url: upstream.url("v2.md"),
    };
    let after_edit = fixture
        .server
        .put_skill(&fixture.admin, Some(cur_rev), edited.clone())
        .await
        .unwrap();
    assert!(matches!(
        fixture
            .server
            .resolve_profile_assets(&profile, SessionId::new(), &prefetched)
            .await,
        Err(ServerError::Conflict)
    ));

    // 2. Upstream fails -> last_fetch_status becomes Failed; deactivate credential too.
    upstream.fail.store(true, Ordering::SeqCst);
    assert!(
        fixture
            .server
            .refetch_skill(&fixture.admin, "race-skill", after_edit.revision, false)
            .await
            .is_err()
    );
    let admin_access = Access {
        actor_id: fixture.admin.actor_id,
        is_admin: true,
    };
    let cred_rev = fixture
        .vault
        .get(admin_access, "edit-cred")
        .await
        .unwrap()
        .revision;
    fixture
        .vault
        .set_active(admin_access, "edit-cred", false, cred_rev)
        .await
        .unwrap();

    // Admin can still disable and switch to Manual while upstream and credential are down.
    let failed_rev = fixture
        .server
        .store
        .get("skills", "race-skill")
        .await
        .unwrap()
        .unwrap()
        .revision;
    let mut disabled = edited;
    disabled.enabled = false;
    disabled.refresh_policy = AssetRefreshPolicy::Manual;
    let saved_disabled = fixture
        .server
        .put_skill(&fixture.admin, Some(failed_rev), disabled.clone())
        .await
        .unwrap();
    assert!(!saved_disabled.value.definition.enabled);
    assert_eq!(
        saved_disabled.value.definition.refresh_policy,
        AssetRefreshPolicy::Manual
    );

    // 3. Non-admin receives HTTP 403 on PUT /api/v1/skills/{id} and POST /api/v1/skills/{id}/refetch.
    let member_id = ActorId::new();
    fixture
        .server
        .create_user(
            &fixture.admin,
            mochiba_accounts::CreateUser {
                principal: mochiba_state::Principal {
                    actor_id: member_id,
                    is_admin: false,
                    profiles: BTreeSet::new(),
                    targets: BTreeSet::new(),
                },
                username: "member-assets".into(),
                password: Some("member-password-123".into()),
            },
        )
        .await
        .unwrap();
    let member_token = fixture
        .server
        .login(mochiba_accounts::Login {
            username: "member-assets".into(),
            password: "member-password-123".into(),
        })
        .await
        .unwrap();
    let app = mochiba_router::router(fixture.server.clone());
    let put_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("PUT")
                .uri("/api/v1/skills/race-skill")
                .header("authorization", format!("Bearer {member_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "expected_revision": saved_disabled.revision,
                        "value": disabled,
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_resp.status(), StatusCode::FORBIDDEN);
    let refetch_resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/v1/skills/race-skill/refetch")
                .header("authorization", format!("Bearer {member_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "expected_revision": saved_disabled.revision,
                    }))
                    .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(refetch_resp.status(), StatusCode::FORBIDDEN);
}
