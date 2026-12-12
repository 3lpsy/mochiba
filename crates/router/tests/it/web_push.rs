use axum::http::StatusCode;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use gatehouse_wire::{ActorId, MAX_PUSH_SUBSCRIPTIONS_PER_USER, ProfileId, RequestId};
use mochiba_accounts::{ApiTokens, CreateUser, IssueToken, UserAccounts};
use mochiba_state::{Gatehouse, Principal};
use mochiba_testkit::{fixture, send};
use notifications::WebPushService;
use ring::{
    agreement::{ECDH_P256, EphemeralPrivateKey},
    rand::SystemRandom,
};
use serde_json::{Value, json};
use std::{os::unix::fs::PermissionsExt, sync::Arc};
use tokio::{io::AsyncWriteExt, net::TcpListener};

fn make_web_push_service(dir: &std::path::Path, allow_private: bool) -> Arc<WebPushService> {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut svc =
        WebPushService::load_or_create(&dir.join("vapid.key"), "https://control.example".into())
            .unwrap();
    if allow_private {
        svc = svc.with_allow_private_for_test();
    }
    Arc::new(svc)
}

fn valid_subscription_payload(endpoint: &str, label: Option<&str>) -> Value {
    let rng = SystemRandom::new();
    let priv_key = EphemeralPrivateKey::generate(&ECDH_P256, &rng).unwrap();
    let pub_key = priv_key.compute_public_key().unwrap();
    let p256dh = URL_SAFE_NO_PAD.encode(pub_key.as_ref());
    let auth = URL_SAFE_NO_PAD.encode([0x33u8; 16]);
    json!({
        "endpoint": endpoint,
        "keys": { "p256dh": p256dh, "auth": auth },
        "label": label,
    })
}

async fn spawn_status_server(status: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let reply =
                format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(reply.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    format!("http://{addr}/push")
}

fn auth_headers(token: &str) -> (String, String) {
    (
        format!("gh_session={token}"),
        mochiba_extractors::browser::csrf(token),
    )
}

#[tokio::test]
async fn web_push_requires_cookie_and_csrf() {
    let (dir, server, _, admin_token) = fixture().await;
    let server = server.with_web_push(make_web_push_service(dir.path(), true));
    let router = mochiba_router::router(server);

    let dummy_id = RequestId::new();
    let delete_path = format!("/api/v1/browser/push/subscriptions/{dummy_id}");
    let endpoints = [
        ("GET", "/api/v1/browser/push/config"),
        ("GET", "/api/v1/browser/push/subscriptions"),
        ("POST", "/api/v1/browser/push/subscriptions"),
        ("DELETE", delete_path.as_str()),
        ("POST", "/api/v1/browser/push/test"),
    ];

    // Unauthenticated and Bearer-only requests are rejected with 401.
    let bearer = format!("Bearer {admin_token}");
    for (method, path) in endpoints {
        assert_eq!(
            send(router.clone(), method, path, &[], Value::Null).await.0,
            StatusCode::UNAUTHORIZED,
            "unauth {method} {path}"
        );
        assert_eq!(
            send(
                router.clone(),
                method,
                path,
                &[("authorization", bearer.as_str())],
                Value::Null,
            )
            .await
            .0,
            StatusCode::UNAUTHORIZED,
            "bearer {method} {path}"
        );
    }

    // Mutating routes without Origin or X-CSRF-Token return 403.
    let (admin_cookie, admin_csrf) = auth_headers(&admin_token);
    let sub_body = valid_subscription_payload("http://127.0.0.1:9/push/r", Some("Restricted"));
    for (method, path) in [
        ("POST", "/api/v1/browser/push/subscriptions"),
        ("DELETE", delete_path.as_str()),
        ("POST", "/api/v1/browser/push/test"),
    ] {
        assert_eq!(
            send(
                router.clone(),
                method,
                path,
                &[("cookie", admin_cookie.as_str())],
                sub_body.clone(),
            )
            .await
            .0,
            StatusCode::FORBIDDEN,
            "missing origin/csrf {method} {path}"
        );
        assert_eq!(
            send(
                router.clone(),
                method,
                path,
                &[
                    ("cookie", admin_cookie.as_str()),
                    ("origin", "https://other.example"),
                    ("x-csrf-token", admin_csrf.as_str()),
                ],
                sub_body.clone(),
            )
            .await
            .0,
            StatusCode::FORBIDDEN,
            "wrong origin {method} {path}"
        );
    }
}

#[tokio::test]
async fn web_push_rejects_restricted_cookie_token_on_all_routes() {
    let (dir, server, admin, _) = fixture().await;
    let server = server.with_web_push(make_web_push_service(dir.path(), true));
    let router = mochiba_router::router(server.clone());

    let dummy_id = RequestId::new();
    let delete_path = format!("/api/v1/browser/push/subscriptions/{dummy_id}");
    let endpoints = [
        ("GET", "/api/v1/browser/push/config"),
        ("GET", "/api/v1/browser/push/subscriptions"),
        ("POST", "/api/v1/browser/push/subscriptions"),
        ("DELETE", delete_path.as_str()),
        ("POST", "/api/v1/browser/push/test"),
    ];

    let member = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [ProfileId::new()].into(),
        targets: ["docker".to_owned(), "local".to_owned()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: member.clone(),
                username: "push-member".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let mut restricted = member.clone();
    restricted.targets.remove("local");
    let restricted_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: restricted,
                expires_at: mochiba_state::service::now() + 300,
            },
        )
        .await
        .unwrap();
    let (restricted_cookie, restricted_csrf) = auth_headers(&restricted_token);
    let restricted_headers = [
        ("cookie", restricted_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", restricted_csrf.as_str()),
    ];
    let sub_body = valid_subscription_payload("http://127.0.0.1:9/push/r", Some("Restricted"));
    for (method, path) in endpoints {
        let body = if method == "POST" && path.ends_with("/subscriptions") {
            sub_body.clone()
        } else {
            Value::Null
        };
        assert_eq!(
            send(router.clone(), method, path, &restricted_headers, body)
                .await
                .0,
            StatusCode::FORBIDDEN,
            "restricted cookie {method} {path}"
        );
    }
}

async fn issue_member_headers(server: &Gatehouse, admin: &Principal) -> (String, String) {
    let member = create_full_member(server, admin).await;
    let token = server
        .issue_token(
            admin,
            IssueToken {
                principal: member,
                expires_at: mochiba_state::service::now() + 300,
            },
        )
        .await
        .unwrap();
    auth_headers(&token)
}

#[tokio::test]
async fn web_push_crud_idempotency_and_owner_isolation() {
    let (dir, server, admin, admin_token) = fixture().await;
    let server = server.with_web_push(make_web_push_service(dir.path(), true));
    let router = mochiba_router::router(server.clone());
    let (admin_cookie, admin_csrf) = auth_headers(&admin_token);
    let admin_auth = [
        ("cookie", admin_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", admin_csrf.as_str()),
    ];

    let (status, _, cfg) = send(
        router.clone(),
        "GET",
        "/api/v1/browser/push/config",
        &[("cookie", admin_cookie.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(cfg["enabled"], true);
    assert!(cfg["vapid_public_key"].as_str().unwrap().len() > 80);

    let (member_cookie, member_csrf) = issue_member_headers(&server, &admin).await;
    let member_auth = [
        ("cookie", member_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", member_csrf.as_str()),
    ];

    let ok_endpoint = spawn_status_server("201 Created").await;
    let body = valid_subscription_payload(&ok_endpoint, Some("Member Laptop"));
    let (status, _, created) = send(
        router.clone(),
        "POST",
        "/api/v1/browser/push/subscriptions",
        &member_auth,
        body,
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let sub_id = created["id"].as_str().unwrap().to_owned();
    assert_eq!(created["endpoint_host"], "127.0.0.1");
    assert_eq!(created["endpoint_fingerprint"].as_str().unwrap().len(), 16);
    assert_eq!(created["label"], "Member Laptop");
    assert!(!created.to_string().contains(&ok_endpoint));
    assert!(created.get("p256dh").is_none() && created.get("auth").is_none());

    // Re-POSTing same endpoint updates idempotently with 200 OK and same id.
    let updated_body = valid_subscription_payload(&ok_endpoint, Some("Renamed Laptop"));
    let (status, _, updated) = send(
        router.clone(),
        "POST",
        "/api/v1/browser/push/subscriptions",
        &member_auth,
        updated_body,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(updated["id"], sub_id);
    assert_eq!(updated["label"], "Renamed Laptop");

    // Admin cannot see or delete member's subscription (strict owner isolation -> 404).
    let (status, _, admin_list) = send(
        router.clone(),
        "GET",
        "/api/v1/browser/push/subscriptions",
        &[("cookie", admin_cookie.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(admin_list["subscriptions"].as_array().unwrap().len(), 0);
    let sub_path = format!("/api/v1/browser/push/subscriptions/{sub_id}");
    assert_eq!(
        send(
            router.clone(),
            "DELETE",
            &sub_path,
            &admin_auth,
            Value::Null
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        send(router, "DELETE", &sub_path, &member_auth, Value::Null)
            .await
            .0,
        StatusCode::OK
    );
}

#[tokio::test]
async fn web_push_test_endpoint_prunes_and_rate_limits() {
    let (dir, server, admin, _) = fixture().await;
    let server = server.with_web_push(make_web_push_service(dir.path(), true));
    let router = mochiba_router::router(server.clone());
    let member = create_full_member(&server, &admin).await;
    let member_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: member,
                expires_at: mochiba_state::service::now() + 300,
            },
        )
        .await
        .unwrap();
    let (member_cookie, member_csrf) = auth_headers(&member_token);
    let member_auth = [
        ("cookie", member_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", member_csrf.as_str()),
    ];

    let ok_endpoint = spawn_status_server("201 Created").await;
    let gone_endpoint = spawn_status_server("410 Gone").await;
    for (ep, label) in [(ok_endpoint, "Active"), (gone_endpoint, "Stale")] {
        assert_eq!(
            send(
                router.clone(),
                "POST",
                "/api/v1/browser/push/subscriptions",
                &member_auth,
                valid_subscription_payload(&ep, Some(label)),
            )
            .await
            .0,
            StatusCode::CREATED
        );
    }

    let (status, _, test_resp) = send(
        router.clone(),
        "POST",
        "/api/v1/browser/push/test",
        &member_auth,
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(test_resp, json!({"sent": 1, "failed": 0, "pruned": 1}));

    // Sliding window rate limit: 4 more test calls succeed (total 5), 6th returns 429.
    for _ in 0..4 {
        assert_eq!(
            send(
                router.clone(),
                "POST",
                "/api/v1/browser/push/test",
                &member_auth,
                Value::Null,
            )
            .await
            .0,
            StatusCode::OK
        );
    }
    assert_eq!(
        send(
            router,
            "POST",
            "/api/v1/browser/push/test",
            &member_auth,
            Value::Null,
        )
        .await
        .0,
        StatusCode::TOO_MANY_REQUESTS
    );
}

#[tokio::test]
async fn web_push_enforces_subscription_cap_and_ssrf_rejection() {
    let (dir, server, _, admin_token) = fixture().await;
    let server = server.with_web_push(make_web_push_service(dir.path(), true));
    let router = mochiba_router::router(server.clone());
    let (admin_cookie, admin_csrf) = auth_headers(&admin_token);
    let admin_auth = [
        ("cookie", admin_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", admin_csrf.as_str()),
    ];
    let ok_endpoint = spawn_status_server("201 Created").await;

    // Subscription cap: 16 distinct devices succeed, 17th returns 400 Bad Request.
    for idx in 0..MAX_PUSH_SUBSCRIPTIONS_PER_USER {
        let ep = format!("{ok_endpoint}/device-{idx}");
        let (status, _, _) = send(
            router.clone(),
            "POST",
            "/api/v1/browser/push/subscriptions",
            &admin_auth,
            valid_subscription_payload(&ep, Some(&format!("Device {idx}"))),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "device {idx}");
    }
    let (status, _, _) = send(
        router,
        "POST",
        "/api/v1/browser/push/subscriptions",
        &admin_auth,
        valid_subscription_payload(&format!("{ok_endpoint}/device-17"), Some("Overflow")),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn web_push_rejects_ssrf_endpoints() {
    let (dir, server, _, admin_token) = fixture().await;
    let strict_server = server.with_web_push(make_web_push_service(dir.path(), false));
    let strict_router = mochiba_router::router(strict_server);
    let (admin_cookie, admin_csrf) = auth_headers(&admin_token);
    let admin_auth = [
        ("cookie", admin_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", admin_csrf.as_str()),
    ];
    for ssrf_endpoint in [
        "http://fcm.googleapis.com/push",
        "https://127.0.0.1/push",
        "https://169.254.169.254/latest/meta-data",
        "https://localhost/push",
        "https://internal.local/push",
    ] {
        let (status, _, _) = send(
            strict_router.clone(),
            "POST",
            "/api/v1/browser/push/subscriptions",
            &admin_auth,
            valid_subscription_payload(ssrf_endpoint, Some("Bad")),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::BAD_REQUEST,
            "SSRF endpoint must be rejected: {ssrf_endpoint}"
        );
    }
}

#[tokio::test]
async fn web_push_create_subscription_enforces_per_user_rate_limit() {
    let (dir, server, _, admin_token) = fixture().await;
    let server = server.with_web_push(make_web_push_service(dir.path(), true));
    let router = mochiba_router::router(server);
    let (admin_cookie, admin_csrf) = auth_headers(&admin_token);
    let admin_auth = [
        ("cookie", admin_cookie.as_str()),
        ("origin", "https://control.example"),
        ("x-csrf-token", admin_csrf.as_str()),
    ];
    let ok_endpoint = spawn_status_server("201 Created").await;
    for idx in 0..20 {
        let (status, _, _) = send(
            router.clone(),
            "POST",
            "/api/v1/browser/push/subscriptions",
            &admin_auth,
            valid_subscription_payload(&ok_endpoint, Some(&format!("Update {idx}"))),
        )
        .await;
        assert!(
            status == StatusCode::CREATED || status == StatusCode::OK,
            "request {idx} returned {status}"
        );
    }
    let (status, _, _) = send(
        router,
        "POST",
        "/api/v1/browser/push/subscriptions",
        &admin_auth,
        valid_subscription_payload(&ok_endpoint, Some("Over limit")),
    )
    .await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
}

async fn create_full_member(server: &Gatehouse, admin: &Principal) -> Principal {
    let member = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: [ProfileId::new()].into(),
        targets: ["local".to_owned()].into(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: member.clone(),
                username: "push-owner".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    member
}
