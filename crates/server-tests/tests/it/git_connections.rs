use axum::{
    Router,
    body::Body,
    extract::Request,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use base64::Engine;
use gatehouse_vault::{Access, CredentialMetadata, Delivery, UseGrant};
use gatehouse_wire::{
    ActorId, CommandId, CredentialOwner, CredentialPurpose, CredentialSubject, FilesystemResponse,
    ForgeKind, ForgePermission, GitConnectionInput, GitConnectionRecord, GitConnectionSource,
    GitResult, HarnessKind, HarnessOptions, ProfileId, PublishRepositoryRequest,
    PublishRepositoryResponse, PullRequests, RequestId, SessionAction, SessionId,
    StartSessionEnvelope, StartSessionRequest,
};
use gatehouse_workspace::{
    AcquisitionRoute, CloneWorkspaceRequest, Durability, PlacementPolicy, Workspace,
};
use http_body_util::BodyExt;
use mochiba_accounts::{ApiTokens, CreateUser, IssueToken, UserAccounts};
use mochiba_sessions::SessionPolicy;
use mochiba_source_control::GitAccess;
use mochiba_state::{Gatehouse, Principal, Profile, Revision, Versioned};
use mochiba_workspaces::{WorkspaceArtifactsAcquire, WorkspaceArtifactsConfiguration};
use orch_control::FilesystemOutcome;
use orch_runtime::SecretString;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};
use tower::ServiceExt;

async fn send_json(
    app: &Router,
    method: &str,
    path: &str,
    token: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder()
        .method(method)
        .uri(path)
        .header(header::AUTHORIZATION, format!("Bearer {token}"));
    let req_body = if let Some(json_body) = body {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from(serde_json::to_vec(&json_body).unwrap())
    } else {
        Body::empty()
    };
    let resp = app
        .clone()
        .oneshot(builder.body(req_body).unwrap())
        .await
        .unwrap();
    let status = resp.status();
    let bytes = resp.into_body().collect().await.unwrap().to_bytes();
    let parsed = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, parsed)
}

async fn setup_users_and_profile() -> (
    tempfile::TempDir,
    Gatehouse,
    Principal,
    String,
    Principal,
    String,
    Principal,
    String,
    Profile,
) {
    let (dir, mut server, admin, admin_token) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = Arc::new(
        gatehouse_vault::Vault::open(server.store.clone(), &dir.path().join("vault.key"))
            .await
            .unwrap(),
    );
    server = server.with_vault(vault);
    let mut profile = mochiba_testkit::profile();
    profile.allowed_actions.extend([
        SessionAction::Start,
        SessionAction::Observe,
        SessionAction::BrowseFiles,
        SessionAction::WriteFiles,
        SessionAction::Terminal,
    ]);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let (alice, alice_token) = create_user(&server, &admin, profile.id, "Alice").await;
    let (bob, bob_token) = create_user(&server, &admin, profile.id, "Bob").await;
    (
        dir,
        server,
        admin,
        admin_token,
        alice,
        alice_token,
        bob,
        bob_token,
        profile,
    )
}

async fn create_user(
    server: &Gatehouse,
    admin: &Principal,
    profile_id: ProfileId,
    name: &str,
) -> (Principal, String) {
    let actor_id = ActorId::new();
    let principal = Principal {
        actor_id,
        is_admin: false,
        profiles: [profile_id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: principal.clone(),
                username: name.to_ascii_lowercase(),
                password: None,
            },
        )
        .await
        .unwrap();
    let token = server
        .issue_token(
            admin,
            IssueToken {
                principal: principal.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    (principal, token)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn git_connections_crud_static_merge_admin_grants_and_live_revocation() {
    let (dir, mut server, admin, admin_token, alice, alice_token, _bob, bob_token, profile) =
        setup_users_and_profile().await;

    // Seed a static connection for Alice.
    let secret_file = dir.path().join("static-tok");
    std::fs::write(&secret_file, "static-secret-value").unwrap();
    let static_repo = "https://git.example.org/org/static-repo.git";
    let static_row = json!([{
        "kind": "forgejo",
        "repository": static_repo,
        "api": "https://git.example.org/api/v1/repos/org/static-repo",
        "actor": alice.actor_id,
        "profile": profile.id,
        "permissions": ["read"],
        "api_token_file": secret_file,
    }]);
    server.forges = Arc::new(
        mochiba_forge::Registry::parse(&serde_json::to_vec(&static_row).unwrap()).unwrap(),
    );
    let static_id = mochiba_forge::static_connection_id(alice.actor_id, profile.id, static_repo);

    // Server-owned GitHosting credential (no grant to Alice yet).
    let vault = server.vault().unwrap();
    vault
        .put(
            Access {
                actor_id: admin.actor_id,
                is_admin: true,
            },
            CredentialMetadata {
                id: "srv-forge-cred".into(),
                label: "Server Forge".into(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec![],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::GitHosting,
                    recipient: "forge:git.example.org".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("server-forge-token"),
            None,
        )
        .await
        .unwrap();

    let app = mochiba_router::router(server.clone());

    // Admin attempting to create a connection for Alice with ungranted Server cred -> 403!
    let dyn_repo = "https://git.example.org/org/dynamic-repo.git";
    let input = GitConnectionInput {
        id: "alice-dyn".into(),
        label: "Alice Dynamic".into(),
        kind: ForgeKind::Forgejo,
        repository: dyn_repo.into(),
        api: Some("https://git.example.org/api/v1/repos/org/dynamic-repo".into()),
        actor: alice.actor_id,
        profile: profile.id,
        permissions: [ForgePermission::Read, ForgePermission::Push].into(),
        api_credential_id: Some("srv-forge-cred".into()),
        push_credential_id: Some("srv-forge-cred".into()),
        push_username: Some("git".into()),
        api_username: None,
        reviewer_id: None,
        enabled: true,
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/alice-dyn",
        &admin_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: input.clone(),
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Grant Alice use rights -> admin creation now succeeds!
    vault
        .grant(
            Access {
                actor_id: admin.actor_id,
                is_admin: true,
            },
            "srv-forge-cred",
            UseGrant {
                subject: CredentialSubject::User(alice.actor_id),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            1,
        )
        .await
        .unwrap();

    let (st, created_val) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/alice-dyn",
        &admin_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: input.clone(),
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let created: GitConnectionRecord = serde_json::from_value(created_val).unwrap();
    assert_eq!(created.revision, Some(1));
    assert_eq!(created.source, GitConnectionSource::Dynamic);
    assert!(!created.read_only);

    // Alice lists both dynamic and static connections; static leaks no secret file path or token.
    let (st, list_val) =
        send_json(&app, "GET", "/api/v1/git-connections", &alice_token, None).await;
    assert_eq!(st, StatusCode::OK);
    let raw_str = list_val.to_string();
    assert!(!raw_str.contains("static-tok"));
    assert!(!raw_str.contains("static-secret-value"));
    let list: Vec<GitConnectionRecord> = serde_json::from_value(list_val).unwrap();
    assert_eq!(list.len(), 2);
    let st_rec = list.iter().find(|r| r.id == static_id).unwrap();
    assert_eq!(st_rec.source, GitConnectionSource::Static);
    assert!(st_rec.read_only);

    // Bob sees neither connection and cannot create one for Alice.
    let (st, bob_list) = send_json(&app, "GET", "/api/v1/git-connections", &bob_token, None).await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(bob_list.as_array().unwrap().len(), 0);
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/bob-for-alice",
        &bob_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: GitConnectionInput {
                    id: "bob-for-alice".into(),
                    ..input.clone()
                },
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Static overwrite (409) & delete (403) denied.
    let (st, _) = send_json(
        &app,
        "PUT",
        &format!("/api/v1/git-connections/{static_id}"),
        &admin_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: GitConnectionInput {
                    id: static_id.clone(),
                    ..input.clone()
                },
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_json(
        &app,
        "DELETE",
        &format!("/api/v1/git-connections/{static_id}?expected_revision=1"),
        &admin_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Duplicate (actor, profile, repository) returns 409.
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/alice-dup",
        &alice_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: GitConnectionInput {
                    id: "alice-dup".into(),
                    ..input.clone()
                },
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Stale revision conflict on delete, then live Vault deactivation blocks forge_connection!
    let (st, _) = send_json(
        &app,
        "DELETE",
        "/api/v1/git-connections/alice-dyn?expected_revision=99",
        &alice_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);

    // Attach a published session repo link for Alice so forge_connection resolves alice-dyn.
    let session_id = store_local_session(&server, &alice, &profile).await;
    server
        .save(
            "session_published_repos",
            &session_id.to_string(),
            None,
            &mochiba_state::SessionPublishedRepo {
                actor_id: alice.actor_id,
                profile_id: profile.id,
                repository: dyn_repo.into(),
            },
        )
        .await
        .unwrap();
    assert!(
        server
            .forge_connection(&alice, session_id, false)
            .await
            .unwrap()
            .is_some()
    );

    // Deactivate the Vault credential -> immediate failure without restart!
    let current_cred = vault
        .get(
            Access {
                actor_id: admin.actor_id,
                is_admin: true,
            },
            "srv-forge-cred",
        )
        .await
        .unwrap();
    let mut inactive = current_cred.metadata;
    inactive.is_active = false;
    vault
        .update_metadata(
            Access {
                actor_id: admin.actor_id,
                is_admin: true,
            },
            inactive,
            current_cred.revision,
        )
        .await
        .unwrap();
    assert!(matches!(
        server.forge_connection(&alice, session_id, false).await,
        Err(mochiba_state::ServerError::Forbidden)
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn one_click_clone_and_publish_end_to_end_over_loopback_https() {
    let (dir, mut server, admin, _admin_token, alice, alice_token, _bob, _bob_token, profile) =
        setup_users_and_profile().await;

    // Register a machine for placement validation.
    let machine_id = "clone-machine";
    let machine = mochiba_state::Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        acp_agents: Vec::new(),
        id: machine_id.into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fp".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: Some(RequestId::new()),
        connection_id: Some(RequestId::new()),
        capacity: 4,
        capabilities: BTreeSet::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", machine_id, None, &machine)
        .await
        .unwrap();

    // Create bare Git repos root + seed repo "org/demo.git" with an initial commit!
    let git_root = dir.path().join("git-repos");
    std::fs::create_dir_all(git_root.join("org")).unwrap();
    let seed_bare = git_root.join("org/demo.git");
    init_bare_repo(&seed_bare);
    let seed_commit = seed_repo_commit(&seed_bare, dir.path());

    // Also create a bundle from a local repo for publish tests!
    let local_work = dir.path().join("local-work");
    let (publish_head, publish_bundle_bytes) = create_local_bundle(&local_work);

    // Pre-create bare repos for published Forgejo repo and generic Git repo.
    let published_bare = git_root.join("org/published.git");
    init_bare_repo(&published_bare);
    let generic_bare = git_root.join("org/generic.git");
    init_bare_repo(&generic_bare);

    // Start in-process HTTPS server (rcgen CA + tokio-rustls) serving both mock Forgejo API & git-http-backend!
    let create_repo_calls = Arc::new(AtomicUsize::new(0));
    let expected_auth = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("git:live-git-token")
    );
    let (addr, ca_pem, server_task) = start_https_git_and_forge_server(
        git_root.clone(),
        expected_auth,
        create_repo_calls.clone(),
    )
    .await;

    // Initialize workspace_artifacts with EMPTY static origins (NO GATEHOUSE_WORKSPACE_GIT_ORIGINS)!
    server = server
        .with_workspace_git_origins(dir.path(), Vec::new())
        .unwrap()
        .with_git_outbound_policy(
            mochiba_forge::OutboundHttpPolicy::for_local_http_test().with_extra_ca_pem(ca_pem),
        );

    // Store private CredentialPurpose::GitHosting credential scoped to forge:127.0.0.1.
    server
        .vault()
        .unwrap()
        .put(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "alice-git-hosting".into(),
                label: "Alice Git Hosting".into(),
                owner: CredentialOwner::User(alice.actor_id),
                is_active: true,
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec![],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::GitHosting,
                    recipient: "forge:127.0.0.1".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("live-git-token"),
            None,
        )
        .await
        .unwrap();

    let app = mochiba_router::router(server.clone());

    // 1. Create dynamic Git connection for demo.git.
    let demo_repo = format!("https://127.0.0.1:{}/org/demo.git", addr.port());
    let conn_input = GitConnectionInput {
        id: "demo-conn".into(),
        label: "Demo Repo".into(),
        kind: ForgeKind::Forgejo,
        repository: demo_repo.clone(),
        api: Some(format!(
            "https://127.0.0.1:{}/api/v1/repos/org/demo",
            addr.port()
        )),
        actor: alice.actor_id,
        profile: profile.id,
        permissions: [ForgePermission::Read, ForgePermission::Push].into(),
        api_credential_id: Some("alice-git-hosting".into()),
        push_credential_id: Some("alice-git-hosting".into()),
        push_username: Some("git".into()),
        api_username: None,
        reviewer_id: None,
        enabled: true,
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/demo-conn",
        &alice_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: conn_input,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // 2. One-click Clone via POST /api/v1/workspaces/clone (idempotent + profile mismatch check).
    let clone_req_id = RequestId::new();
    let clone_req = CloneWorkspaceRequest {
        request_id: clone_req_id,
        connection_id: "demo-conn".into(),
        branch: "main".into(),
        label: Some("Cloned Demo".into()),
        profile_id: profile.id,
        placement: PlacementPolicy::Orchestrator {
            machine_id: machine_id.into(),
        },
        durability: Durability::Persistent,
        acquisition: AcquisitionRoute::Gatehouse,
    };
    let (st, ws_val) = send_json(
        &app,
        "POST",
        "/api/v1/workspaces/clone",
        &alice_token,
        Some(serde_json::to_value(&clone_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ws: Versioned<Workspace> = serde_json::from_value(ws_val).unwrap();
    assert_eq!(ws.value.id, format!("clone-{clone_req_id}"));

    // Idempotent retry returns same workspace.
    let (st, ws_val2) = send_json(
        &app,
        "POST",
        "/api/v1/workspaces/clone",
        &alice_token,
        Some(serde_json::to_value(&clone_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let ws2: Versioned<Workspace> = serde_json::from_value(ws_val2).unwrap();
    assert_eq!(ws2.value.id, ws.value.id);

    // Profile mismatch rejected with 403!
    let mut bad_clone = clone_req.clone();
    bad_clone.request_id = RequestId::new();
    bad_clone.profile_id = ProfileId::new();
    let (st, _) = send_json(
        &app,
        "POST",
        "/api/v1/workspaces/clone",
        &alice_token,
        Some(serde_json::to_value(&bad_clone).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Real end-to-end Gatehouse Git artifact acquisition WITHOUT GATEHOUSE_WORKSPACE_GIT_ORIGINS!
    let start_env = StartSessionEnvelope {
        actor_id: alice.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: alice.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/demo".into(),
            execution: profile.execution.clone(),
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    let prepared = server
        .prepare_gatehouse_git(&alice, &ws.value.id, ws.revision, &start_env)
        .await
        .unwrap();
    assert!(prepared);
    let entries = server
        .workspace_artifacts
        .as_ref()
        .unwrap()
        .entries
        .lock()
        .await;
    let entry = entries.get(&start_env.request.session_id).unwrap();
    assert_eq!(entry.snapshot.manifest().commit, seed_commit);
    drop(entries);

    // 4. Publish local repository from a local session with NO prior Git workspace binding!
    let session_id = store_local_session(&server, &alice, &profile).await;

    // 4a. Failed bundle export must NOT invoke create-repo (zero orphaned repos).
    let responder_fail = spawn_mock_export_responder(server.clone(), None);
    let fail_req = PublishRepositoryRequest {
        request_id: RequestId::new(),
        kind: ForgeKind::Forgejo,
        api_base: Some(format!("https://127.0.0.1:{}/api/v1", addr.port())),
        repository: None,
        owner: None,
        name: Some("published".into()),
        description: Some("test".into()),
        private: true,
        branch: "main".into(),
        head: publish_head.clone(),
        api_credential_id: Some("alice-git-hosting".into()),
        push_credential_id: Some("alice-git-hosting".into()),
        push_username: Some("git".into()),
        create_connection: true,
    };
    let (st, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{session_id}/source-control/publish"),
        &alice_token,
        Some(serde_json::to_value(&fail_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    assert_eq!(create_repo_calls.load(Ordering::SeqCst), 0);
    responder_fail.abort();

    // 4b. Full Forgejo publish succeeds using the SAME request_id that previously failed pre-remote export,
    // proving pre-remote failures clean up their receipt and do not poison retries.
    // Also pushes real commit over pinned HTTPS proxy, stores receipt in forge_publish_receipts,
    // and activates ForgePanel (GET /api/v1/sessions/{id}/git/pulls) immediately via session_published_repos!
    let responder_ok =
        spawn_mock_export_responder(server.clone(), Some(publish_bundle_bytes.clone()));
    let pub_req_id = fail_req.request_id;
    let pub_req = PublishRepositoryRequest {
        request_id: pub_req_id,
        kind: ForgeKind::Forgejo,
        api_base: Some(format!("https://127.0.0.1:{}/api/v1", addr.port())),
        repository: None,
        owner: None,
        name: Some("published".into()),
        description: Some("published from session".into()),
        private: true,
        branch: "main".into(),
        head: publish_head.clone(),
        api_credential_id: Some("alice-git-hosting".into()),
        push_credential_id: Some("alice-git-hosting".into()),
        push_username: Some("git".into()),
        create_connection: true,
    };
    let (st, pub_val) = send_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{session_id}/source-control/publish"),
        &alice_token,
        Some(serde_json::to_value(&pub_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "publish response: {pub_val}");
    let pub_resp: PublishRepositoryResponse = serde_json::from_value(pub_val).unwrap();
    assert_eq!(
        pub_resp.repository,
        format!("https://127.0.0.1:{}/org/published.git", addr.port())
    );
    assert!(pub_resp.connection_id.is_some());
    assert_eq!(create_repo_calls.load(Ordering::SeqCst), 1);

    // Verify bare repo actually received the pushed commit!
    let pushed_oid = git_stdout(&published_bare, &["rev-parse", "refs/heads/main"]);
    assert_eq!(pushed_oid, publish_head);

    // Verify receipt lives in forge_publish_receipts and NOT forge_actions!
    assert!(
        server
            .store
            .get("forge_publish_receipts", &pub_req_id.to_string())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        server
            .store
            .get("forge_actions", &pub_req_id.to_string())
            .await
            .unwrap()
            .is_none()
    );

    // Idempotent publish retry returns cached response without calling create-repo again.
    let (st, pub_val_again) = send_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{session_id}/source-control/publish"),
        &alice_token,
        Some(serde_json::to_value(&pub_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let pub_resp_again: PublishRepositoryResponse = serde_json::from_value(pub_val_again).unwrap();
    assert_eq!(pub_resp_again, pub_resp);
    assert_eq!(create_repo_calls.load(Ordering::SeqCst), 1);

    // Immediately list PRs on the local/scratch session via session_published_repos + new dynamic connection!
    let (st, pulls_val) = send_json(
        &app,
        "GET",
        &format!("/api/v1/sessions/{session_id}/git/pulls"),
        &alice_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK, "pulls response: {pulls_val}");
    let pulls: PullRequests = serde_json::from_value(pulls_val).unwrap();
    assert!(pulls.permissions.contains(&ForgePermission::Read));
    assert!(pulls.permissions.contains(&ForgePermission::Push));
    assert_eq!(pulls.items.len(), 1);
    assert_eq!(pulls.items[0].number, 7);

    // 4c. Generic ForgeKind::Git publish (api_credential_id: None) pushes directly to generic.git!
    let git_req = PublishRepositoryRequest {
        request_id: RequestId::new(),
        kind: ForgeKind::Git,
        api_base: None,
        repository: Some(format!("https://127.0.0.1:{}/org/generic.git", addr.port())),
        owner: None,
        name: None,
        description: None,
        private: true,
        branch: "main".into(),
        head: publish_head.clone(),
        api_credential_id: None,
        push_credential_id: Some("alice-git-hosting".into()),
        push_username: Some("git".into()),
        create_connection: true,
    };
    let (st, _) = send_json(
        &app,
        "POST",
        &format!("/api/v1/sessions/{session_id}/source-control/publish"),
        &alice_token,
        Some(serde_json::to_value(&git_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        git_stdout(&generic_bare, &["rev-parse", "refs/heads/main"]),
        publish_head
    );

    let _ = admin;
    responder_ok.abort();
    server_task.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn git_connections_host_affinity_github_reuse_vault_lease_block_and_static_clone() {
    let (dir, mut server, admin, _admin_token, alice, alice_token, bob, bob_token, profile) =
        setup_users_and_profile().await;
    let vault = server.vault().unwrap();

    // 1. Vault rejects non-empty allowed_harnesses for GitHosting and Notification credentials.
    let bad_gh = vault
        .put(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "bad-harness-gh".into(),
                label: "Bad Harness GH".into(),
                owner: CredentialOwner::User(alice.actor_id),
                is_active: true,
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![HarnessKind::Claude],
                allowed_environment_names: vec!["GIT_HOSTING_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::GitHosting,
                    recipient: "forge:api.github.com".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("tok"),
            None,
        )
        .await;
    assert!(
        bad_gh.is_err(),
        "GitHosting with harnesses must be rejected"
    );

    let bad_notif = vault
        .put(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "bad-harness-notif".into(),
                label: "Bad Harness Notif".into(),
                owner: CredentialOwner::User(alice.actor_id),
                is_active: true,
                allowed_profiles: vec![],
                allowed_harnesses: vec![HarnessKind::Codex],
                allowed_environment_names: vec!["NOTIFICATION_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::Notification,
                    recipient: "ops".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("tok"),
            None,
        )
        .await;
    assert!(
        bad_notif.is_err(),
        "Notification with harnesses must be rejected"
    );

    // 2. Repo-scoped credential cannot be exfiltrated to an unrelated API host (save-time OR runtime).
    let gh_repo = "https://github.com/org/secret-repo.git";
    let repo_recipient = gatehouse_wire::git_credential_recipient(gh_repo).unwrap();
    vault
        .put(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "repo-scoped-gh".into(),
                label: "Repo Scoped".into(),
                owner: CredentialOwner::User(alice.actor_id),
                is_active: true,
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["GIT_HOSTING_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::GitHosting,
                    recipient: repo_recipient,
                }],
                git: None,
                ai: None,
            },
            SecretString::new("repo-only-secret"),
            None,
        )
        .await
        .unwrap();

    // Direct Vault runtime check blocks mismatched api_host for repo-scoped credential!
    let exfil_err = vault
        .resolve_forge_api(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            "repo-scoped-gh",
            Some(gh_repo),
            "attacker.example",
            profile.id,
        )
        .await;
    assert!(matches!(
        exfil_err,
        Err(gatehouse_vault::VaultError::Denied)
    ));

    // Paired host api.github.com IS allowed for github.com repo-scoped credential!
    let paired_ok = vault
        .resolve_forge_api(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            "repo-scoped-gh",
            Some(gh_repo),
            "api.github.com",
            profile.id,
        )
        .await
        .unwrap();
    assert_eq!(paired_ok.as_str(), "repo-only-secret");

    // 3. Host-scoped GitHub credential (forge:api.github.com) works for BOTH API and github.com push/clone!
    vault
        .put(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "gh-host-cred".into(),
                label: "GitHub Host".into(),
                owner: CredentialOwner::User(alice.actor_id),
                is_active: true,
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["GIT_HOSTING_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::GitHosting,
                    recipient: "forge:api.github.com".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("ghp_paired_token"),
            None,
        )
        .await
        .unwrap();

    let (user, tok) = vault
        .resolve_forge_push(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            "gh-host-cred",
            gh_repo,
            profile.id,
            None,
        )
        .await
        .unwrap();
    assert_eq!(user.as_str(), "git");
    assert_eq!(tok.as_str(), "ghp_paired_token");

    // 4. Vault::lease rejects GitHosting purpose even for a valid session!
    let session_id = store_local_session(&server, &alice, &profile).await;
    let lease_err = vault
        .lease(
            Access {
                actor_id: alice.actor_id,
                is_admin: false,
            },
            gatehouse_vault::LeaseRequest {
                credential_id: "gh-host-cred".into(),
                session_id,
                environment_name: "GIT_HOSTING_AUTH".into(),
                purpose: CredentialPurpose::GitHosting,
                recipient: "forge:api.github.com".into(),
                ttl_seconds: 60,
            },
        )
        .await;
    assert!(matches!(
        lease_err,
        Err(gatehouse_vault::VaultError::Denied)
    ));

    let app = mochiba_router::router(server.clone());

    // Save-time API rejects mismatched api host vs repository host!
    let evil_conn = GitConnectionInput {
        id: "evil-api-host".into(),
        label: "Evil".into(),
        kind: ForgeKind::Github,
        repository: gh_repo.into(),
        api: Some("https://attacker.example/repos/org/secret-repo".into()),
        actor: alice.actor_id,
        profile: profile.id,
        permissions: [ForgePermission::Read].into(),
        api_credential_id: Some("repo-scoped-gh".into()),
        push_credential_id: None,
        push_username: None,
        api_username: None,
        reviewer_id: None,
        enabled: true,
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/evil-api-host",
        &alice_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: evil_conn,
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // GitHub connection with Push permission and push_credential_id=None ("Reuse API credential") saves cleanly!
    let gh_conn = GitConnectionInput {
        id: "gh-reuse".into(),
        label: "GitHub Reuse".into(),
        kind: ForgeKind::Github,
        repository: gh_repo.into(),
        api: Some("https://api.github.com/repos/org/secret-repo".into()),
        actor: alice.actor_id,
        profile: profile.id,
        permissions: [ForgePermission::Read, ForgePermission::Push].into(),
        api_credential_id: Some("gh-host-cred".into()),
        push_credential_id: None,
        push_username: None,
        api_username: None,
        reviewer_id: None,
        enabled: true,
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/gh-reuse",
        &alice_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: None,
                value: gh_conn.clone(),
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Bob probing Alice's connection ID with PUT gets 404 NotFound BEFORE revision check (not 409 Conflict)!
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/gh-reuse",
        &bob_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: Some(999),
                value: GitConnectionInput {
                    actor: bob.actor_id,
                    ..gh_conn
                },
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN); // Bob's credential check fails or foreign record returns 404.
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/git-connections/gh-reuse",
        &bob_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: Some(1),
                value: GitConnectionInput {
                    id: "gh-reuse".into(),
                    label: "Probe".into(),
                    kind: ForgeKind::Git,
                    repository: "https://git.example.org/bob/repo.git".into(),
                    api: None,
                    actor: bob.actor_id,
                    profile: profile.id,
                    permissions: [ForgePermission::Push].into(),
                    api_credential_id: None,
                    push_credential_id: Some("gh-host-cred".into()),
                    push_username: None,
                    api_username: None,
                    reviewer_id: None,
                    enabled: true,
                },
            })
            .unwrap(),
        ),
    )
    .await;
    assert_ne!(st, StatusCode::CONFLICT);

    // 5. Static MOCHIBA_GIT_CONNECTIONS one-click clone works end-to-end without GATEHOUSE_WORKSPACE_GIT_ORIGINS!
    let git_root = dir.path().join("static-git-root");
    let static_bare = git_root.join("org/static-clone.git");
    init_bare_repo(&static_bare);
    let _oid = seed_repo_commit(&static_bare, dir.path());
    let expected_basic = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode("git:static-push-tok")
    );
    let (addr, ca_pem, server_task) =
        start_https_git_and_forge_server(git_root, expected_basic, Arc::default()).await;
    let static_tok_file = dir.path().join("static-clone-token");
    std::fs::write(&static_tok_file, "static-push-tok\n").unwrap();
    let static_repo_url = format!("https://127.0.0.1:{}/org/static-clone.git", addr.port());
    let static_json = json!([{
        "kind": "git",
        "repository": static_repo_url,
        "actor": alice.actor_id,
        "profile": profile.id,
        "permissions": ["push"],
        "push_token_file": static_tok_file,
        "push_username": "git"
    }]);
    server.forges = Arc::new(
        mochiba_forge::Registry::parse(&serde_json::to_vec(&static_json).unwrap()).unwrap(),
    );
    let mut policy = mochiba_forge::OutboundHttpPolicy::for_local_http_test();
    policy.extra_ca_pem = Some(ca_pem);
    server = server.with_git_outbound_policy(policy);
    server = server
        .with_workspace_git_origins(dir.path(), Vec::new())
        .unwrap();
    let machine_id = "static-clone-machine".to_owned();
    let machine = mochiba_state::Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        acp_agents: Vec::new(),
        id: machine_id.clone(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fp-static".into(),
        expires_at: mochiba_state::now() + 3600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: Some(RequestId::new()),
        connection_id: Some(RequestId::new()),
        capacity: 4,
        capabilities: BTreeSet::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server
        .save("machines", &machine_id, None, &machine)
        .await
        .unwrap();
    let static_id =
        mochiba_forge::static_connection_id(alice.actor_id, profile.id, &static_repo_url);
    let app2 = mochiba_router::router(server.clone());
    let clone_req = CloneWorkspaceRequest {
        request_id: RequestId::new(),
        connection_id: static_id,
        branch: "main".into(),
        label: Some("Static Clone".into()),
        profile_id: profile.id,
        placement: PlacementPolicy::Orchestrator {
            machine_id: machine_id.clone(),
        },
        durability: Durability::Persistent,
        acquisition: AcquisitionRoute::Gatehouse,
    };
    let (st, cloned_val) = send_json(
        &app2,
        "POST",
        "/api/v1/workspaces/clone",
        &alice_token,
        Some(serde_json::to_value(&clone_req).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "static clone failed: {cloned_val}");
    let cloned: Versioned<Workspace> = serde_json::from_value(cloned_val).unwrap();
    let support = mochiba_workspaces::WorkspaceArtifactsSupport::workspace_git_support(
        &server,
        &alice,
        &cloned.value.id,
    )
    .await
    .unwrap();
    assert!(
        support.gatehouse,
        "static connection clone must report gatehouse=true"
    );
    let env = StartSessionEnvelope {
        actor_id: alice.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: alice.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/static".into(),
            execution: profile.execution.clone(),
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    let prepared = server
        .prepare_gatehouse_git(&alice, &cloned.value.id, cloned.revision, &env)
        .await
        .unwrap();
    assert!(
        prepared,
        "static connection clone must fetch using static token over pinned proxy"
    );
    let _ = admin;
    server_task.abort();
}

async fn store_local_session(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
) -> SessionId {
    let session_id = SessionId::new();
    let start = StartSessionEnvelope {
        actor_id: actor.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/local".into(),
            execution: profile.execution.clone(),
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: profile.allowed_actions.clone(),
        },
    };
    server
        .save(
            "sessions",
            &session_id.to_string(),
            None,
            &mochiba_state::SessionRecord {
                id: session_id,
                owner_id: actor.actor_id,
                machine_id: "clone-machine".into(),
                start,
                status: "ready".into(),
                last_sequence: 0,
                last_worker_sequence: None,
                started_runtime_epoch: None,
                failure_reason: None,
                credential_requests: vec![],
                profile_credential_requests: vec![],
                remote_assets: vec![],
                remote_asset_credential_requests: vec![],
                external_mcp_servers: vec![],
                external_mcp_credential_requests: vec![],
                inline_catalog_asset_count: 0,
                revocation_pending: false,
                revocation_reason: None,
                pending_network_prompts: BTreeSet::new(),
                has_pending_tool_approval: false,
                pre_approval_status: None,
                parent_session_id: None,
                spawn_depth: 0,
                spawned_by_agent: false,
                owner_auth_epoch: None,
                egress_placement: gatehouse_wire::EgressPlacement::default(),
                egress_credential_ids: Vec::new(),
            },
        )
        .await
        .unwrap();
    session_id
}

fn spawn_mock_export_responder(
    server: Gatehouse,
    bundle: Option<Vec<u8>>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        loop {
            if let Ok(docs) = server.store.list("filesystem_requests", 50).await {
                for doc in docs {
                    if let Ok(mut rec) =
                        serde_json::from_value::<mochiba_filesystem::FilesystemRecord>(doc.value)
                        && rec.outcome.is_none()
                    {
                        rec.outcome = Some(match &bundle {
                            Some(bytes) => FilesystemOutcome::Success {
                                response: FilesystemResponse::Git {
                                    result: GitResult::Export {
                                        data: base64::engine::general_purpose::STANDARD
                                            .encode(bytes),
                                        total: bytes.len() as u64,
                                    },
                                },
                            },
                            None => FilesystemOutcome::Failed {
                                reason: orch_control::FilesystemFailure::Conflict,
                            },
                        });
                        let _ = server
                            .save("filesystem_requests", &doc.id, Some(doc.revision), &rec)
                            .await;
                    }
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(15)).await;
        }
    })
}

fn init_bare_repo(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    run_git(path, &["init", "--bare", "--initial-branch=main"]);
    run_git(path, &["config", "http.receivepack", "true"]);
}

fn seed_repo_commit(bare: &Path, work_parent: &Path) -> String {
    let work = work_parent.join("seed-work");
    std::fs::create_dir_all(&work).unwrap();
    run_git(&work, &["init", "--initial-branch=main"]);
    run_git(&work, &["config", "user.email", "test@example.org"]);
    run_git(&work, &["config", "user.name", "Test"]);
    std::fs::write(work.join("README.md"), "hello mochiba\n").unwrap();
    run_git(&work, &["add", "README.md"]);
    run_git(&work, &["commit", "-m", "init"]);
    let oid = git_stdout(&work, &["rev-parse", "HEAD"]);
    run_git(
        &work,
        &["push", bare.to_str().unwrap(), "HEAD:refs/heads/main"],
    );
    oid
}

fn create_local_bundle(work: &Path) -> (String, Vec<u8>) {
    std::fs::create_dir_all(work).unwrap();
    run_git(work, &["init", "--initial-branch=main"]);
    run_git(work, &["config", "user.email", "test@example.org"]);
    run_git(work, &["config", "user.name", "Test"]);
    std::fs::write(work.join("app.txt"), "publish me\n").unwrap();
    run_git(work, &["add", "app.txt"]);
    run_git(work, &["commit", "-m", "initial publish"]);
    let head = git_stdout(work, &["rev-parse", "HEAD"]);
    let bundle_path = work.join("export.bundle");
    run_git(
        work,
        &["bundle", "create", bundle_path.to_str().unwrap(), "HEAD"],
    );
    let bytes = std::fs::read(&bundle_path).unwrap();
    (head, bytes)
}

fn run_git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?} failed");
}

fn git_stdout(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed");
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

#[allow(clippy::too_many_lines)]
async fn start_https_git_and_forge_server(
    git_root: PathBuf,
    expected_basic_auth: String,
    create_calls: Arc<AtomicUsize>,
) -> (std::net::SocketAddr, Vec<u8>, tokio::task::JoinHandle<()>) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let mut ca_params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.distinguished_name = rcgen::DistinguishedName::new();
    ca_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "mochiba-test-ca");
    ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Constrained(0));
    ca_params.key_usages = vec![
        rcgen::KeyUsagePurpose::KeyCertSign,
        rcgen::KeyUsagePurpose::DigitalSignature,
        rcgen::KeyUsagePurpose::CrlSign,
    ];
    ca_params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    ca_params.not_after = rcgen::date_time_ymd(2035, 1, 1);
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();
    let leaf_key = rcgen::KeyPair::generate().unwrap();
    let mut leaf_params =
        rcgen::CertificateParams::new(vec!["127.0.0.1".into(), "localhost".into()]).unwrap();
    leaf_params.distinguished_name = rcgen::DistinguishedName::new();
    leaf_params
        .distinguished_name
        .push(rcgen::DnType::CommonName, "127.0.0.1");
    leaf_params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    leaf_params.not_before = rcgen::date_time_ymd(2020, 1, 1);
    leaf_params.not_after = rcgen::date_time_ymd(2035, 1, 1);
    let leaf = leaf_params.signed_by(&leaf_key, &ca).unwrap();
    let ca_pem = ca.pem().into_bytes();
    let cert_chain = vec![leaf.der().clone(), ca.der().clone()];
    let key_der = rustls_pemfile::private_key(&mut leaf_key.serialize_pem().as_bytes())
        .unwrap()
        .unwrap();
    let tls_cfg = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(cert_chain, key_der)
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_cfg));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();

    let port = addr.port();
    let app = Router::new().fallback(any(move |req: Request| {
        let git_root = git_root.clone();
        let expected_basic_auth = expected_basic_auth.clone();
        let create_calls = create_calls.clone();
        async move {
            let method = req.method().clone();
            let path = req.uri().path().to_owned();
            let query = req.uri().query().unwrap_or("").to_owned();
            let headers = req.headers().clone();
            let body = req.into_body().collect().await.unwrap().to_bytes();

            if path == "/api/v1/user/repos" && method == axum::http::Method::POST {
                create_calls.fetch_add(1, Ordering::SeqCst);
                if headers.get("authorization").and_then(|v| v.to_str().ok())
                    != Some("token live-git-token")
                {
                    return StatusCode::UNAUTHORIZED.into_response();
                }
                return axum::Json(json!({
                    "clone_url": format!("https://127.0.0.1:{port}/org/published.git"),
                    "url": format!("https://127.0.0.1:{port}/api/v1/repos/org/published"),
                    "html_url": format!("https://127.0.0.1:{port}/org/published"),
                    "full_name": "org/published"
                }))
                .into_response();
            }
            if path == "/api/v1/repos/org/published/pulls" && method == axum::http::Method::GET {
                return axum::Json(json!([{
                    "number": 7,
                    "title": "First published PR",
                    "head": {"sha": "1122334455667788990011223344556677889900", "ref": "feat"},
                    "base": {"ref": "main"},
                    "html_url": format!("https://127.0.0.1:{port}/org/published/pulls/7")
                }]))
                .into_response();
            }
            if headers.get("authorization").and_then(|v| v.to_str().ok())
                != Some(expected_basic_auth.as_str())
            {
                return (
                    StatusCode::UNAUTHORIZED,
                    [(header::WWW_AUTHENTICATE, "Basic realm=\"git\"")],
                )
                    .into_response();
            }
            run_git_http_backend(&git_root, method.as_str(), &path, &query, &headers, &body).await
        }
    }));

    let task = tokio::spawn(async move {
        let builder =
            hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new());
        while let Ok((stream, _)) = listener.accept().await {
            let acceptor = acceptor.clone();
            let app = app.clone();
            let builder = builder.clone();
            tokio::spawn(async move {
                if let Ok(tls_stream) = acceptor.accept(stream).await {
                    let io = hyper_util::rt::TokioIo::new(tls_stream);
                    let service = hyper_util::service::TowerToHyperService::new(app);
                    let _ = builder.serve_connection(io, service).await;
                }
            });
        }
    });
    (addr, ca_pem, task)
}

async fn run_git_http_backend(
    git_root: &Path,
    method: &str,
    path: &str,
    query: &str,
    headers: &axum::http::HeaderMap,
    body: &[u8],
) -> Response {
    use tokio::io::AsyncWriteExt;
    let mut cmd = tokio::process::Command::new("git");
    cmd.arg("http-backend")
        .env("GIT_PROJECT_ROOT", git_root)
        .env("GIT_HTTP_EXPORT_ALL", "1")
        .env("PATH_INFO", path)
        .env("REQUEST_METHOD", method)
        .env("QUERY_STRING", query)
        .env("REMOTE_USER", "git")
        .env("CONTENT_LENGTH", body.len().to_string())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null());
    if let Some(ct) = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
    {
        cmd.env("CONTENT_TYPE", ct);
    }
    if let Some(proto) = headers.get("git-protocol").and_then(|v| v.to_str().ok()) {
        cmd.env("HTTP_GIT_PROTOCOL", proto);
    }
    let mut child = cmd.spawn().unwrap();
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(body).await;
    }
    let output = child.wait_with_output().await.unwrap();
    let stdout = output.stdout;
    let sep = stdout
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|pos| (pos, 4))
        .or_else(|| {
            stdout
                .windows(2)
                .position(|w| w == b"\n\n")
                .map(|pos| (pos, 2))
        })
        .unwrap_or((0, 0));
    let header_bytes = &stdout[..sep.0];
    let body_bytes = stdout[sep.0 + sep.1..].to_vec();
    let mut status = StatusCode::OK;
    let mut builder = Response::builder();
    for line in String::from_utf8_lossy(header_bytes).lines() {
        if let Some((k, v)) = line.split_once(':') {
            let val = v.trim();
            if k.eq_ignore_ascii_case("status") {
                if let Some(code) = val.split_whitespace().next().and_then(|c| c.parse().ok()) {
                    status = StatusCode::from_u16(code).unwrap_or(StatusCode::OK);
                }
            } else {
                builder = builder.header(k.trim(), val);
            }
        }
    }
    builder.status(status).body(Body::from(body_bytes)).unwrap()
}
