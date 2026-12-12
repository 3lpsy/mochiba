use gatehouse_wire::ActorId;
use mochiba_accounts::{ApiTokens, OidcAccounts, UserAccounts};
use mochiba_accounts::{CreateUser, IssueToken, Login};
use mochiba_enrollment::EnrollmentService;
use mochiba_sessions::SessionPolicy;
use mochiba_state::{Principal, ServerError};
use mochiba_testkit::{fixture, profile};

#[tokio::test]
async fn accounts_tokens_recheck_revocation_and_do_not_persist_passwords() {
    let (_dir, server, admin, bootstrap) = fixture().await;
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "alice".into(),
                password: Some("test-password-long".into()),
            },
        )
        .await
        .unwrap();
    let token = server
        .login(Login {
            username: "alice".into(),
            password: "test-password-long".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        server.authenticate(&token).await.unwrap().actor_id,
        user.actor_id
    );
    assert!(matches!(
        server
            .issue_token(
                &user,
                IssueToken {
                    principal: admin.clone(),
                    expires_at: mochiba_state::now() + 60
                }
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    server
        .revoke_token(&user, &mochiba_state::digest(token.as_bytes()))
        .await
        .unwrap();
    assert!(server.authenticate(&token).await.is_err());
    server.bootstrap(admin.actor_id, &bootstrap).await.unwrap();
    let user_doc = server
        .store
        .get("users", &user.actor_id.to_string())
        .await
        .unwrap()
        .unwrap();
    assert!(!user_doc.value.to_string().contains("test-password-long"));
    assert!(
        server
            .store
            .list("tokens", 100)
            .await
            .unwrap()
            .iter()
            .all(|doc| !doc.value.to_string().contains(&token))
    );
}
#[tokio::test]
async fn http_authentication_and_profile_writes_enforce_current_access() {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;
    let (_dir, server, _admin, token) = fixture().await;
    let app = mochiba_router::router(server);
    let value = profile();
    let uri = format!("/api/v1/profiles/{}", value.id);
    let request = || {
        Request::builder()
            .method("PUT")
            .uri(&uri)
            .header("content-type", "application/json")
    };
    let body = serde_json::to_vec(&mochiba_state::Revision {
        expected_revision: None,
        value,
    })
    .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request().body(Body::from(body.clone())).unwrap())
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.clone()
            .oneshot(
                request()
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::from(body.clone()))
                    .unwrap()
            )
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    assert_eq!(
        app.oneshot(
            request()
                .header("authorization", format!("Bearer {token}"))
                .body(Body::from(body))
                .unwrap()
        )
        .await
        .unwrap()
        .status(),
        StatusCode::CONFLICT
    );
}
#[tokio::test]
async fn enrollment_is_one_identity_requires_approval_and_replays_same_csr() {
    let (_dir, server, admin, _) = fixture().await;
    let profile = profile();
    let id = profile.id;
    server.put_profile(&admin, None, profile).await.unwrap();
    let token = server
        .mint_enrollment(
            &admin,
            mochiba_enrollment::MintEnrollment {
                machine_name: "runner".into(),
                profile_id: id,
                requires_approval: true,
            },
        )
        .await
        .unwrap();
    assert!(gatehouse_identity::EnrollmentToken::parse(token.clone()).is_ok());
    let csr = gatehouse_identity::generate_csr().unwrap();
    let request = orch_control::EnrollmentRpcRequest {
        machine_name: "runner".into(),
        certificate_request_pem: csr.certificate_request_pem.into_bytes(),
        bootstrap_token: token.clone(),
    };
    let pending = server.enroll(&request).await.unwrap();
    assert_eq!(pending.state, "pending");
    server
        .approve_enrollment(&admin, &pending.enrollment_id)
        .await
        .unwrap();
    let issued = server.enroll(&request).await.unwrap();
    assert_eq!(issued.state, "approved");
    assert_eq!(
        server.enroll(&request).await.unwrap().certificate_pem,
        issued.certificate_pem
    );
    let mut different = request.clone();
    different.certificate_request_pem = gatehouse_identity::generate_csr()
        .unwrap()
        .certificate_request_pem
        .into_bytes();
    assert!(server.enroll(&different).await.is_err());
    assert_eq!(server.store.list("machines", 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn external_accounts_require_admin_links_and_can_disable_local_login() {
    let (_dir, mut server, admin, bootstrap) = fixture().await;
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "external".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        server
            .login(Login {
                username: "external".into(),
                password: "irrelevant-password".into(),
            })
            .await,
        Err(ServerError::Unauthenticated)
    ));
    assert!(matches!(
        server
            .link_oidc(&user, "https://issuer.example", "subject", user.actor_id)
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(matches!(
        server
            .link_oidc(&admin, "http://issuer.example", "subject", user.actor_id)
            .await,
        Err(ServerError::Invalid)
    ));
    server
        .link_oidc(&admin, "https://issuer.example", "subject", user.actor_id)
        .await
        .unwrap();
    assert!(matches!(
        server
            .link_oidc(&admin, "https://issuer.example", "subject", admin.actor_id)
            .await,
        Err(ServerError::Conflict)
    ));
    server.is_local_login_enabled = false;
    assert!(matches!(
        server
            .login(Login {
                username: "external".into(),
                password: "irrelevant-password".into(),
            })
            .await,
        Err(ServerError::Forbidden)
    ));
    assert!(server.authenticate(&bootstrap).await.unwrap().is_admin);
    let document = server
        .store
        .get("users", &user.actor_id.to_string())
        .await
        .unwrap()
        .unwrap();
    assert!(document.value["password_hash"].is_null());
}

#[tokio::test]
async fn account_http_updates_revoke_tokens_without_exposing_hashes() {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use tower::ServiceExt;
    let (_dir, server, admin, bootstrap) = fixture().await;
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: ["local".to_owned()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: user.clone(),
                username: "linked".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let token = server
        .issue_token(
            &user,
            IssueToken {
                principal: user.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    let app = mochiba_router::router(server.clone());
    let uri = format!("/api/v1/users/{}", user.actor_id);
    let response = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&uri)
                .header("authorization", format!("Bearer {bootstrap}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["cache-control"], "no-store");
    let body = axum::body::to_bytes(response.into_body(), 8192)
        .await
        .unwrap();
    let metadata: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert!(metadata.get("password_hash").is_none());
    let update = serde_json::json!({ "expected_revision": metadata["revision"],
        "principal": user, "enabled": false });
    let request = |bearer: &str| {
        Request::builder()
            .method("PUT")
            .uri(&uri)
            .header("authorization", format!("Bearer {bearer}"))
            .header("content-type", "application/json")
            .body(Body::from(update.to_string()))
            .unwrap()
    };
    assert_eq!(
        app.clone().oneshot(request(&token)).await.unwrap().status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.oneshot(request(&bootstrap)).await.unwrap().status(),
        StatusCode::OK
    );
    assert!(matches!(
        server.authenticate(&token).await,
        Err(ServerError::Unauthenticated)
    ));
}
