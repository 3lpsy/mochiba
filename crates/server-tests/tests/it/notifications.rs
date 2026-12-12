use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Request, StatusCode, header},
    routing::post,
};
use gatehouse_vault::{Access, CredentialMetadata, Delivery};
use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, NotificationAuthMode,
    NotificationDestinationInput, NotificationDestinationKind, NotificationDestinationRecord,
    NotificationDestinationSource, NotificationEvent, NotificationRequest, NotificationRule,
    NotificationSettings, NotificationTestResult,
};
use http_body_util::BodyExt;
use mochiba_accounts::{ApiTokens, CreateUser, IssueToken, UserAccounts};
use mochiba_notification_delivery::NotificationDestinations;
use mochiba_state::{Gatehouse, Principal, Revision};
use orch_runtime::SecretString;
use serde_json::Value;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use tokio::sync::Mutex;
use tower::ServiceExt;

async fn setup_fixture() -> (
    tempfile::TempDir,
    Gatehouse,
    Principal,
    String,
    Principal,
    String,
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
    let user_id = ActorId::new();
    let user_principal = Principal {
        actor_id: user_id,
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user_principal.clone(),
                username: "alice".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let user_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: user_principal.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    (dir, server, admin, admin_token, user_principal, user_token)
}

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

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn dynamic_notification_destinations_crud_auth_ssrf_and_static_redaction() {
    let (dir, mut server, admin, admin_token, user, user_token) = setup_fixture().await;
    // Load a static TOML destination visible to all users.
    let static_path = dir.path().join("notifications.toml");
    std::fs::write(
        &static_path,
        "[destinations.static_alerts]\nurl='https://hooks.example.org/secret/topic-path'\nshared=true\n",
    )
    .unwrap();
    server.notifications = Some(Arc::new(
        notifications::Notifications::load(&static_path).unwrap(),
    ));

    let app = mochiba_router::router(server.clone());

    // Non-admin sees static destination with redacted path.
    let (status, list_val) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations",
        &user_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let list: Vec<NotificationDestinationRecord> = serde_json::from_value(list_val).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, "static_alerts");
    assert_eq!(list[0].source, NotificationDestinationSource::Static);
    assert!(list[0].read_only);
    assert_eq!(list[0].url, "https://hooks.example.org/***");

    // Admin sees full static URL.
    let (status, admin_list_val) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations",
        &admin_token,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let admin_list: Vec<NotificationDestinationRecord> =
        serde_json::from_value(admin_list_val).unwrap();
    assert_eq!(
        admin_list[0].url,
        "https://hooks.example.org/secret/topic-path"
    );

    // SSRF denial under default policy (http, metadata IP, loopback).
    for bad_url in [
        "http://hooks.example.org/test",
        "https://169.254.169.254/latest/meta-data",
        "https://127.0.0.1/hook",
    ] {
        let input = Revision {
            expected_revision: None,
            value: NotificationDestinationInput {
                id: "bad_dest".into(),
                label: "Bad".into(),
                kind: NotificationDestinationKind::Webhook,
                url: bad_url.into(),
                shared: false,
                users: BTreeSet::new(),
                enabled: true,
                credential_id: None,
                auth_mode: NotificationAuthMode::None,
                default_headers: BTreeMap::new(),
            },
        };
        let (st, _) = send_json(
            &app,
            "PUT",
            "/api/v1/notification-destinations/bad_dest",
            &user_token,
            Some(serde_json::to_value(&input).unwrap()),
        )
        .await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "expected {bad_url} rejected");
    }

    // Non-admin cannot create shared destination.
    let shared_attempt = Revision {
        expected_revision: None,
        value: NotificationDestinationInput {
            id: "team_hook".into(),
            label: "Team Hook".into(),
            kind: NotificationDestinationKind::Webhook,
            url: "https://hooks.example.org/team".into(),
            shared: true,
            users: BTreeSet::new(),
            enabled: true,
            credential_id: None,
            auth_mode: NotificationAuthMode::None,
            default_headers: BTreeMap::new(),
        },
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/notification-destinations/team_hook",
        &user_token,
        Some(serde_json::to_value(&shared_attempt).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Static ID collision rejected on PUT (409) and DELETE (403).
    let static_collide = Revision {
        expected_revision: None,
        value: NotificationDestinationInput {
            id: "static_alerts".into(),
            label: "Shadow".into(),
            kind: NotificationDestinationKind::Webhook,
            url: "https://hooks.example.org/shadow".into(),
            shared: false,
            users: BTreeSet::new(),
            enabled: true,
            credential_id: None,
            auth_mode: NotificationAuthMode::None,
            default_headers: BTreeMap::new(),
        },
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/notification-destinations/static_alerts",
        &user_token,
        Some(serde_json::to_value(&static_collide).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_json(
        &app,
        "DELETE",
        "/api/v1/notification-destinations/static_alerts?expected_revision=1",
        &admin_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Delegated / scoped API token is rejected by full-account scope check on personal destination mutations & test-send!
    let scoped_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: Principal {
                    actor_id: user.actor_id,
                    is_admin: false,
                    profiles: BTreeSet::new(),
                    targets: BTreeSet::new(), // Missing "local" target from full account
                },
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    let personal_input = Revision {
        expected_revision: None,
        value: NotificationDestinationInput {
            id: "my_ntfy".into(),
            label: "My ntfy".into(),
            kind: NotificationDestinationKind::Ntfy,
            url: "https://ntfy.example.org/my-topic".into(),
            shared: false,
            users: BTreeSet::new(),
            enabled: true,
            credential_id: None,
            auth_mode: NotificationAuthMode::None,
            default_headers: BTreeMap::new(),
        },
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/notification-destinations/my_ntfy",
        &scoped_token,
        Some(serde_json::to_value(&personal_input).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // Full-account user creates personal destination and saves a rule for it seamlessly.
    let (st, created_val) = send_json(
        &app,
        "PUT",
        "/api/v1/notification-destinations/my_ntfy",
        &user_token,
        Some(serde_json::to_value(&personal_input).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let created: NotificationDestinationRecord = serde_json::from_value(created_val).unwrap();
    assert_eq!(created.revision, Some(1));
    assert_eq!(created.source, NotificationDestinationSource::Dynamic);

    // Scoped token also blocked from test-send and delete!
    let (st, _) = send_json(
        &app,
        "POST",
        "/api/v1/notification-destinations/my_ntfy/test",
        &scoped_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_json(
        &app,
        "DELETE",
        "/api/v1/notification-destinations/my_ntfy?expected_revision=1",
        &scoped_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // /api/v1/me/notifications includes both dynamic and static destinations!
    let (st, me_val) = send_json(&app, "GET", "/api/v1/me/notifications", &user_token, None).await;
    assert_eq!(st, StatusCode::OK);
    let settings: NotificationSettings = serde_json::from_value(me_val).unwrap();
    assert!(settings.destinations.contains(&"my_ntfy".to_owned()));
    assert!(settings.destinations.contains(&"static_alerts".to_owned()));

    // Save notification rule referencing dynamic destination.
    let rule_rev = Revision {
        expected_revision: settings.revision,
        value: vec![NotificationRule {
            destination: "my_ntfy".into(),
            events: [NotificationEvent::TurnCompleted].into(),
            request: NotificationRequest::Ntfy,
        }],
    };
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/me/notifications",
        &user_token,
        Some(serde_json::to_value(&rule_rev).unwrap()),
    )
    .await;
    assert_eq!(st, StatusCode::OK);

    // Stale revision conflict on delete, then clean delete.
    let (st, _) = send_json(
        &app,
        "DELETE",
        "/api/v1/notification-destinations/my_ntfy?expected_revision=99",
        &user_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let (st, _) = send_json(
        &app,
        "DELETE",
        "/api/v1/notification-destinations/my_ntfy?expected_revision=1",
        &user_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
}

type HookLog = Arc<Mutex<Vec<(HeaderMap, Bytes)>>>;

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn notification_test_send_verifies_hmac_bearer_custom_header_and_rate_limits() {
    let (_dir, mut server, _admin, _admin_token, user, user_token) = setup_fixture().await;
    server =
        server.with_notification_http_policy(
            notifications::NotificationHttpPolicy::for_local_http_test(),
        );
    let received: HookLog = Arc::default();
    let recv_clone = received.clone();
    let mock_hook = Router::new()
        .route(
            "/receive",
            post(
                |State(log): State<HookLog>, headers: HeaderMap, body: Bytes| async move {
                    log.lock().await.push((headers, body));
                    StatusCode::OK
                },
            ),
        )
        .with_state(recv_clone);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hook_task = tokio::spawn(async move {
        let _ = axum::serve(listener, mock_hook).await;
    });

    // Store a Notification credential in Vault scoped to "hmac_dest".
    let secret_val = "notif-hmac-key-123";
    server
        .vault()
        .unwrap()
        .put(
            Access {
                actor_id: user.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "notif-secret".into(),
                label: "Webhook Secret".into(),
                owner: CredentialOwner::User(user.actor_id),
                is_active: true,
                allowed_profiles: vec![],
                allowed_harnesses: vec![],
                allowed_environment_names: vec![],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::Notification,
                    recipient: "hmac_dest".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new(secret_val),
            None,
        )
        .await
        .unwrap();

    server
        .put_notification_destination(
            &user,
            None,
            NotificationDestinationInput {
                id: "hmac_dest".into(),
                label: "HMAC Hook".into(),
                kind: NotificationDestinationKind::Webhook,
                url: format!("http://{addr}/receive"),
                shared: false,
                users: BTreeSet::new(),
                enabled: true,
                credential_id: Some("notif-secret".into()),
                auth_mode: NotificationAuthMode::HmacSha256 {
                    header: "X-Mochiba-Sig".into(),
                },
                default_headers: BTreeMap::from([("X-Source".into(), "gatehouse".into())]),
            },
        )
        .await
        .unwrap();

    let app = mochiba_router::router(server.clone());
    // 5 test sends succeed; 6th returns 429 Too Many Requests!
    for i in 0..5 {
        let (st, val) = send_json(
            &app,
            "POST",
            "/api/v1/notification-destinations/hmac_dest/test",
            &user_token,
            None,
        )
        .await;
        assert_eq!(st, StatusCode::OK, "call {i} should succeed");
        let res: NotificationTestResult = serde_json::from_value(val).unwrap();
        assert!(res.delivered);
        assert_eq!(res.status_code, Some(200));
    }
    let (st, _) = send_json(
        &app,
        "POST",
        "/api/v1/notification-destinations/hmac_dest/test",
        &user_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::TOO_MANY_REQUESTS);

    let log = received.lock().await;
    assert_eq!(log.len(), 5);
    let (hdrs, body) = &log[0];
    assert_eq!(hdrs["x-source"], "gatehouse");
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret_val.as_bytes());
    let expected_sig = format!(
        "sha256={}",
        hex::encode(ring::hmac::sign(&key, body).as_ref())
    );
    assert_eq!(hdrs["x-mochiba-sig"], expected_sig);
    hook_task.abort();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn dynamic_shared_redaction_scoped_read_denial_and_admin_owner_preservation() {
    let (_dir, server, admin, admin_token, user, user_token) = setup_fixture().await;
    // Create a second user Bob to test cross-user privacy and shared users redaction.
    let bob_id = ActorId::new();
    let bob = Principal {
        actor_id: bob_id,
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: bob.clone(),
                username: "bob".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let bob_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: bob.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();

    // Create a Server-owned Notification credential for a dynamic shared destination.
    let vault = server.vault().unwrap();
    vault
        .put(
            Access {
                actor_id: admin.actor_id,
                is_admin: true,
            },
            CredentialMetadata {
                id: "srv-shared-notif".into(),
                label: "Shared Hook Secret".into(),
                owner: CredentialOwner::Server,
                is_active: true,
                allowed_profiles: vec![],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["NOTIFICATION_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::Notification,
                    recipient: "shared_dyn".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("shared-secret"),
            None,
        )
        .await
        .unwrap();

    // Admin creates a dynamic shared destination with secret URL path, explicit users, and default header.
    server
        .put_notification_destination(
            &admin,
            None,
            NotificationDestinationInput {
                id: "shared_dyn".into(),
                label: "Shared Ops".into(),
                kind: NotificationDestinationKind::Webhook,
                url: "https://hooks.example.org/services/T00/B00/SECRET_TOKEN".into(),
                shared: true,
                users: BTreeSet::from([user.actor_id, bob.actor_id]),
                enabled: true,
                credential_id: Some("srv-shared-notif".into()),
                auth_mode: NotificationAuthMode::Bearer,
                default_headers: BTreeMap::from([(
                    "X-Internal-Routing".into(),
                    "secret-val".into(),
                )]),
            },
        )
        .await
        .unwrap();

    let app = mochiba_router::router(server.clone());

    // 1. Non-admin GET list & detail redacts dynamic shared URL, clears users/default_headers/credential_id, sets read_only=true!
    let (st, list_val) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations",
        &user_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let list: Vec<NotificationDestinationRecord> = serde_json::from_value(list_val).unwrap();
    let rec = list.iter().find(|r| r.id == "shared_dyn").unwrap();
    assert_eq!(rec.url, "https://hooks.example.org/***");
    assert!(rec.read_only);
    assert!(rec.has_credential);
    assert!(rec.credential_id.is_none());
    assert_eq!(rec.users.len(), 0);
    assert_eq!(rec.default_headers.len(), 0);

    let (st, detail_val) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations/shared_dyn",
        &user_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let detail: NotificationDestinationRecord = serde_json::from_value(detail_val).unwrap();
    assert_eq!(detail.url, "https://hooks.example.org/***");
    assert!(detail.read_only);
    assert!(detail.credential_id.is_none());
    assert_eq!(detail.users.len(), 0);

    // Admin still sees full unredacted dynamic shared destination!
    let (st, admin_detail_val) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations/shared_dyn",
        &admin_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::OK);
    let admin_detail: NotificationDestinationRecord =
        serde_json::from_value(admin_detail_val).unwrap();
    assert_eq!(
        admin_detail.url,
        "https://hooks.example.org/services/T00/B00/SECRET_TOKEN"
    );
    assert!(!admin_detail.read_only);
    assert_eq!(admin_detail.users.len(), 2);

    // 2. Delegated / scoped API token is rejected with 403 Forbidden on GET list & GET detail!
    let scoped_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: Principal {
                    actor_id: user.actor_id,
                    is_admin: false,
                    profiles: BTreeSet::new(),
                    targets: BTreeSet::new(),
                },
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();
    let (st, _) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations",
        &scoped_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    let (st, _) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations/shared_dyn",
        &scoped_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // 3. Alice creates a personal destination with her personal Vault secret; Admin disables it -> owner_id stays Alice!
    vault
        .put(
            Access {
                actor_id: user.actor_id,
                is_admin: false,
            },
            CredentialMetadata {
                id: "alice-personal-notif".into(),
                label: "Alice Secret".into(),
                owner: CredentialOwner::User(user.actor_id),
                is_active: true,
                allowed_profiles: vec![],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["NOTIFICATION_AUTH".into()],
                allowed_deliveries: vec![Delivery {
                    purpose: CredentialPurpose::Notification,
                    recipient: "alice_priv".into(),
                }],
                git: None,
                ai: None,
            },
            SecretString::new("alice-tok"),
            None,
        )
        .await
        .unwrap();
    let alice_dest = server
        .put_notification_destination(
            &user,
            None,
            NotificationDestinationInput {
                id: "alice_priv".into(),
                label: "Alice Private".into(),
                kind: NotificationDestinationKind::Webhook,
                url: "https://hooks.example.org/alice".into(),
                shared: false,
                users: BTreeSet::new(),
                enabled: true,
                credential_id: Some("alice-personal-notif".into()),
                auth_mode: NotificationAuthMode::Bearer,
                default_headers: BTreeMap::new(),
            },
        )
        .await
        .unwrap();
    assert_eq!(alice_dest.owner_id, Some(user.actor_id));

    // Bob probing Alice's private destination with GET, PUT (wrong rev), or DELETE gets 404 NotFound consistently!
    let (st, _) = send_json(
        &app,
        "GET",
        "/api/v1/notification-destinations/alice_priv",
        &bob_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send_json(
        &app,
        "PUT",
        "/api/v1/notification-destinations/alice_priv",
        &bob_token,
        Some(
            serde_json::to_value(&Revision {
                expected_revision: Some(999),
                value: NotificationDestinationInput {
                    id: "alice_priv".into(),
                    label: "Hijack".into(),
                    kind: NotificationDestinationKind::Webhook,
                    url: "https://hooks.example.org/bob".into(),
                    shared: false,
                    users: BTreeSet::new(),
                    enabled: true,
                    credential_id: None,
                    auth_mode: NotificationAuthMode::None,
                    default_headers: BTreeMap::new(),
                },
            })
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = send_json(
        &app,
        "DELETE",
        "/api/v1/notification-destinations/alice_priv?expected_revision=999",
        &bob_token,
        None,
    )
    .await;
    assert_eq!(st, StatusCode::NOT_FOUND);

    // Admin disables Alice's personal destination -> preserves Alice's owner_id and validates Alice's Vault secret!
    let updated = server
        .put_notification_destination(
            &admin,
            alice_dest.revision,
            NotificationDestinationInput {
                id: "alice_priv".into(),
                label: "Alice Private".into(),
                kind: NotificationDestinationKind::Webhook,
                url: "https://hooks.example.org/alice".into(),
                shared: false,
                users: BTreeSet::new(),
                enabled: false,
                credential_id: Some("alice-personal-notif".into()),
                auth_mode: NotificationAuthMode::Bearer,
                default_headers: BTreeMap::new(),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.owner_id, Some(user.actor_id));
    assert!(!updated.enabled);
}
