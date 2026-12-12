use gatehouse_wire::ActorId;
use mochiba_accounts::{CreateUser, IssueToken, Login, prelude::*};
use mochiba_state::{Gatehouse, Principal, ServerError};
#[tokio::test]
async fn lists_only_owned_api_tokens_without_secrets_and_revokes() {
    let (_directory, server, admin, bootstrap) = mochiba_testkit::fixture().await;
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
                username: "token-user".into(),
                password: Some("token-user-passphrase".into()),
            },
        )
        .await
        .unwrap();
    server
        .login(Login {
            username: "token-user".into(),
            password: "token-user-passphrase".into(),
        })
        .await
        .unwrap();
    assert!(
        server
            .api_tokens(&user, None, 1)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let mut secrets = Vec::new();
    for _ in 0..2 {
        secrets.push(
            server
                .issue_token(
                    &user,
                    IssueToken {
                        principal: user.clone(),
                        expires_at: mochiba_state::now() + 60,
                    },
                )
                .await
                .unwrap(),
        );
    }
    assert!(
        server
            .api_tokens(&admin, None, 100)
            .await
            .unwrap()
            .items
            .is_empty()
    );
    let first = server.api_tokens(&user, None, 1).await.unwrap();
    let second = server
        .api_tokens(&user, first.next.as_deref(), 1)
        .await
        .unwrap();
    assert_eq!(first.items.len(), 1);
    assert_eq!(second.items.len(), 1);
    assert!(second.next.is_none());
    assert_ne!(first.items[0].id, second.items[0].id);
    let encoded = serde_json::to_string(&first).unwrap();
    assert!(!encoded.contains(&bootstrap));
    for secret in &secrets {
        assert!(!encoded.contains(secret));
    }
    assert!(matches!(
        server
            .revoke_token(
                &Principal {
                    actor_id: ActorId::new(),
                    ..user.clone()
                },
                &first.items[0].id
            )
            .await,
        Err(ServerError::Forbidden)
    ));
    server
        .revoke_token(&user, &first.items[0].id)
        .await
        .unwrap();
    let revoked = secrets
        .iter()
        .find(|secret| mochiba_state::digest(secret.as_bytes()) == first.items[0].id)
        .unwrap();
    assert!(server.authenticate(revoked).await.is_err());
    assert!(server.api_tokens(&user, None, 1).await.unwrap().items[0].revoked);
    ensure_invalid_page(&server, &user).await;
}

#[tokio::test]
async fn api_token_scope_and_global_lifetime_limits_are_enforced() {
    let (_directory, server, admin, _bootstrap) = mochiba_testkit::fixture().await;
    let owner = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: ["local".to_owned()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: owner.clone(),
                username: "scoped-user".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    for requested in [
        Principal {
            is_admin: true,
            ..owner.clone()
        },
        Principal {
            targets: ["docker".into()].into(),
            ..owner.clone()
        },
        admin,
    ] {
        assert!(matches!(
            server
                .issue_token(
                    &owner,
                    IssueToken {
                        principal: requested,
                        expires_at: mochiba_state::now() + 60
                    }
                )
                .await,
            Err(ServerError::Forbidden)
        ));
    }
    for expires_at in [0, mochiba_state::now() + 32 * 86400] {
        assert!(matches!(
            server
                .issue_token(
                    &owner,
                    IssueToken {
                        principal: owner.clone(),
                        expires_at
                    }
                )
                .await,
            Err(ServerError::Invalid)
        ));
    }
    assert!(
        server
            .api_tokens(&owner, None, 100)
            .await
            .unwrap()
            .items
            .is_empty()
    );
}

#[tokio::test]
async fn token_http_list_requires_authentication_and_omits_token_values() {
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use http_body_util::BodyExt;
    use tower::ServiceExt;
    let (_directory, server, admin, bootstrap) = mochiba_testkit::fixture().await;
    let issued = server
        .issue_token(
            &admin,
            IssueToken {
                principal: admin.clone(),
                expires_at: mochiba_state::now() + 60,
            },
        )
        .await
        .unwrap();
    let router = mochiba_router::router(server);
    let denied = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/v1/tokens")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    let allowed = router
        .oneshot(
            Request::builder()
                .uri("/api/v1/tokens?limit=1")
                .header("authorization", format!("Bearer {bootstrap}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(allowed.status(), StatusCode::OK);
    let bytes = allowed.into_body().collect().await.unwrap().to_bytes();
    let body = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!body.contains(&issued));
    let json: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(json["items"].as_array().unwrap().len(), 1);
    assert!(json["items"][0].get("token").is_none());
}

async fn ensure_invalid_page(server: &Gatehouse, user: &Principal) {
    assert!(
        server
            .api_tokens(user, Some("../other"), 100)
            .await
            .is_err()
    );
    assert!(server.api_tokens(user, None, 101).await.is_err());
}

#[tokio::test]
async fn http_delegation_caps_parent_expiry_and_rejects_cookie_type_bypass() {
    use axum::http::StatusCode;
    let (_directory, server, admin, _) = mochiba_testkit::fixture().await;
    let expiry = mochiba_state::now() + 60;
    let parent = server
        .issue_token(
            &admin,
            IssueToken {
                principal: admin.clone(),
                expires_at: expiry,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        issue_http(&server, &parent, &admin, expiry + 60, false).await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        issue_http(&server, &parent, &admin, expiry - 10, false).await,
        StatusCode::OK
    );
    assert_eq!(
        issue_http(&server, &parent, &admin, expiry + 60, true).await,
        StatusCode::FORBIDDEN
    );
    server
        .revoke_token(&admin, &mochiba_state::digest(parent.as_bytes()))
        .await
        .unwrap();
    assert_eq!(
        issue_http(&server, &parent, &admin, expiry - 10, false).await,
        StatusCode::UNAUTHORIZED
    );
    let browser_user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: browser_user.clone(),
                username: "browser-user".into(),
                password: Some("browser-user-passphrase".into()),
            },
        )
        .await
        .unwrap();
    let browser = server
        .login(Login {
            username: "browser-user".into(),
            password: "browser-user-passphrase".into(),
        })
        .await
        .unwrap();
    assert_eq!(
        issue_http(&server, &browser, &browser_user, expiry + 3600, true).await,
        StatusCode::OK
    );
}

async fn issue_http(
    server: &Gatehouse,
    parent: &str,
    principal: &Principal,
    expires_at: u64,
    is_cookie: bool,
) -> axum::http::StatusCode {
    use axum::{body::Body, http::Request};
    use tower::ServiceExt;
    let mut request = Request::builder()
        .method("POST")
        .uri("/api/v1/tokens")
        .header("content-type", "application/json");
    if is_cookie {
        request = request
            .header("host", "localhost")
            .header("origin", "http://localhost")
            .header("cookie", format!("gh_session={parent}"))
            .header(
                "x-csrf-token",
                mochiba_state::digest(format!("gatehouse-browser-csrf:{parent}").as_bytes()),
            );
    } else {
        request = request.header("authorization", format!("Bearer {parent}"));
    }
    let body = serde_json::json!({"principal":principal,"expires_at":expires_at});
    mochiba_router::router(server.clone())
        .oneshot(
            request
                .body(Body::from(serde_json::to_vec(&body).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}
