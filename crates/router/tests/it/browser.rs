use axum::http::{StatusCode, header};
use mochiba_accounts::CreateUser;
use mochiba_accounts::UserAccounts;
use mochiba_state::{Gatehouse, Principal};
use mochiba_testkit::{fixture, send};
use serde_json::{Value, json};

#[tokio::test]
async fn api_bearer_takes_precedence_and_browser_routes_require_a_cookie() {
    let (_dir, server, _, token) = fixture().await;
    let router = mochiba_router::router(server);
    let cookie = format!("gh_session={token}");
    let bearer = format!("Bearer {token}");
    for (path, headers) in [
        (
            "/api/v1/me",
            vec![
                ("authorization", "Basic invalid"),
                ("cookie", cookie.as_str()),
            ],
        ),
        (
            "/api/v1/me",
            vec![
                ("authorization", "Bearer invalid"),
                ("cookie", cookie.as_str()),
            ],
        ),
        (
            "/api/v1/browser/me",
            vec![("authorization", bearer.as_str())],
        ),
    ] {
        let (status, _, _) = send(router.clone(), "GET", path, &headers, Value::Null).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn browser_cookie_csrf_origin_logout_and_current_user_rights() {
    let (_dir, server, admin, _) = fixture().await;
    let user = create_browser_user(&server, &admin).await;
    let router = mochiba_router::router(server.clone());
    let credentials = json!({"username":"browser-user","password":"mock-password-long"});
    assert_eq!(
        send(
            router.clone(),
            "POST",
            "/api/v1/browser/login",
            &[("origin", "https://other.example")],
            credentials.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, headers, body) = send(
        router.clone(),
        "POST",
        "/api/v1/browser/login",
        &[("origin", "https://control.example")],
        credentials,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.get("token").is_none());
    let set_cookie = headers.get(header::SET_COOKIE).unwrap().to_str().unwrap();
    assert!(
        set_cookie.contains("HttpOnly")
            && set_cookie.contains("Secure")
            && set_cookie.contains("SameSite=Strict")
    );
    let cookie = set_cookie.split(';').next().unwrap();
    let (_, _, me) = send(
        router.clone(),
        "GET",
        "/api/v1/browser/me",
        &[("cookie", cookie)],
        Value::Null,
    )
    .await;
    assert_eq!(me["principal"]["actor_id"], json!(user.actor_id));
    let csrf = me["csrf_token"].as_str().unwrap();
    for extra in [
        vec![("origin", "https://control.example")],
        vec![("origin", "https://other.example"), ("x-csrf-token", csrf)],
        vec![
            ("origin", "https://control.example"),
            ("authorization", "Bearer bogus"),
        ],
    ] {
        let mut headers = vec![("cookie", cookie)];
        headers.extend(extra);
        assert_eq!(
            send(
                router.clone(),
                "POST",
                "/api/v1/browser/logout",
                &headers,
                Value::Null
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }
    let auth = [
        ("cookie", cookie),
        ("origin", "https://control.example"),
        ("x-csrf-token", csrf),
    ];
    assert_eq!(
        send(
            router.clone(),
            "POST",
            "/api/v1/browser/logout",
            &auth,
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        send(
            router,
            "GET",
            "/api/v1/browser/me",
            &[("cookie", cookie)],
            Value::Null
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}
#[tokio::test]
async fn disabled_account_invalidates_existing_cookie_and_bearer_still_works() {
    let (_dir, server, admin, token) = fixture().await;
    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");
    assert_eq!(
        send(
            router.clone(),
            "GET",
            "/api/v1/catalog/profiles",
            &[("authorization", &bearer)],
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    let cookie = format!("gh_session={token}");
    assert_eq!(
        send(
            router.clone(),
            "GET",
            "/api/v1/browser/me",
            &[("cookie", &cookie)],
            Value::Null
        )
        .await
        .0,
        StatusCode::OK
    );
    server
        .set_user(&admin, &admin.actor_id.to_string(), 1, admin.clone(), false)
        .await
        .unwrap();
    assert_eq!(
        send(
            router,
            "GET",
            "/api/v1/browser/me",
            &[("cookie", &cookie)],
            Value::Null
        )
        .await
        .0,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn configured_origin_pins_csrf_and_cookie_security_for_local_development() {
    let (_dir, server, _, token) = fixture().await;
    let public = "https://public.example";
    let normalized = "https://public.example:443/";
    assert!(
        server
            .clone()
            .with_editor_origin(public)
            .unwrap()
            .with_browser_origin(normalized)
            .is_err()
    );
    assert!(
        server
            .clone()
            .with_browser_origin(public)
            .unwrap()
            .with_editor_origin(normalized)
            .is_err()
    );
    assert!(
        server
            .clone()
            .with_browser_origin("http://public.example")
            .is_err()
    );
    assert!(
        server
            .clone()
            .with_browser_origin("https://public.example/path")
            .is_err()
    );
    let server = server.with_browser_origin("http://localhost:8080").unwrap();
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(header::HOST, "internal-container:8080".parse().unwrap());
    headers.insert(header::ORIGIN, "http://localhost:8080".parse().unwrap());
    assert!(mochiba_extractors::browser::ensure_origin(&server, &headers).is_ok());
    assert!(!mochiba_extractors::browser::is_secure_cookie(
        &server, &headers
    ));
    headers.insert(header::ORIGIN, "http://127.0.0.1:8080".parse().unwrap());
    assert!(mochiba_extractors::browser::ensure_origin(&server, &headers).is_err());
    headers.insert(
        header::ORIGIN,
        "http://internal-container:8080".parse().unwrap(),
    );
    assert!(mochiba_extractors::browser::ensure_origin(&server, &headers).is_err());
    let server = server
        .with_browser_origin("https://localhost:8080")
        .unwrap();
    assert!(mochiba_extractors::browser::is_secure_cookie(
        &server, &headers
    ));
    let router = mochiba_router::router(server);
    let (_, _, config) = send(router, "GET", "/api/v1/browser/config", &[], Value::Null).await;
    assert_eq!(config, json!({"local_login":true,"oidc":false}));
    assert!(!config.to_string().contains(&token));
}

#[test]
fn csrf_rejections_name_the_csrf_header() {
    let token = "b".repeat(64);
    let mut headers = axum::http::HeaderMap::new();
    assert_eq!(
        mochiba_extractors::browser::ensure_csrf(&headers, &token),
        Err("missing_csrf_token")
    );
    headers.insert("x-csrf-token", "wrong".parse().unwrap());
    assert_eq!(
        mochiba_extractors::browser::ensure_csrf(&headers, &token),
        Err("csrf_mismatch")
    );
    let csrf = mochiba_extractors::browser::csrf(&token);
    headers.insert("x-csrf-token", csrf.parse().unwrap());
    assert_eq!(
        mochiba_extractors::browser::ensure_csrf(&headers, &token),
        Ok(())
    );
}

async fn create_browser_user(server: &Gatehouse, admin: &Principal) -> Principal {
    let user = Principal {
        actor_id: gatehouse_wire::ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::default(),
        targets: std::collections::BTreeSet::default(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: user.clone(),
                username: "browser-user".into(),
                password: Some("mock-password-long".into()),
            },
        )
        .await
        .unwrap();
    user
}

#[tokio::test]
async fn public_assets_and_spa_do_not_hide_unknown_api_routes() {
    let (_dir, server, _, _) = fixture().await;
    let public = tempfile::tempdir().unwrap();
    std::fs::write(
        public.path().join("index.html"),
        "<!doctype html><title>Fixture</title>",
    )
    .unwrap();
    std::fs::create_dir_all(public.path().join("assets/fonts")).unwrap();
    std::fs::write(
        public
            .path()
            .join("assets/fonts/inter-latin-wght-normal.woff2"),
        b"wOF2fixture",
    )
    .unwrap();
    let router = mochiba_router::router_with_public(server, public.path()).unwrap();
    let (status, headers, _) = send(router.clone(), "GET", "/", &[], Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert!(
        headers
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("text/html")
    );
    let (font_status, font_headers, _) = send(
        router.clone(),
        "GET",
        "/assets/fonts/inter-latin-wght-normal.woff2",
        &[],
        Value::Null,
    )
    .await;
    assert_eq!(font_status, StatusCode::OK);
    assert_eq!(
        font_headers
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "font/woff2"
    );
    assert!(
        font_headers
            .get(header::CACHE_CONTROL)
            .unwrap()
            .to_str()
            .unwrap()
            .contains("no-cache")
    );
    assert_eq!(
        send(router, "GET", "/api/v1/missing", &[], Value::Null)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}
