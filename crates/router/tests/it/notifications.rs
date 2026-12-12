use axum::{
    body::Body,
    http::{Method, Request, StatusCode},
};
use gatehouse_wire::{ActorId, ProfileId};
use mochiba_accounts::{ApiTokens, UserAccounts};
use mochiba_accounts::{CreateUser, IssueToken};
use mochiba_state::Principal;
use serde_json::{Value, json};
use tower::ServiceExt;

async fn status(
    server: &mochiba_state::Gatehouse,
    method: Method,
    token: &str,
    value: &Value,
) -> StatusCode {
    mochiba_router::router(server.clone())
        .oneshot(
            Request::builder()
                .uri("/api/v1/me/notifications")
                .method(method)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(value.to_string()))
                .unwrap(),
        )
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn account_wide_rules_require_the_owners_full_grant() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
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
                username: "member".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let mut restricted = member.clone();
    restricted.targets.remove("local");
    let write = json!({"expected_revision":null,"value":[]});
    for (principal, expected) in [
        (restricted, StatusCode::FORBIDDEN),
        (member, StatusCode::OK),
    ] {
        let token = server
            .issue_token(
                &admin,
                IssueToken {
                    principal,
                    expires_at: mochiba_state::service::now() + 300,
                },
            )
            .await
            .unwrap();
        assert_eq!(
            status(&server, Method::GET, &token, &Value::Null).await,
            expected
        );
        assert_eq!(status(&server, Method::PUT, &token, &write).await, expected);
    }
}

#[tokio::test]
async fn retired_rules_can_be_removed_individually_but_not_added_or_changed() {
    let (_dir, server, admin, token) = mochiba_testkit::fixture().await;
    let first = json!({"destination":"retired-a","events":["approval"],"request":{"type":"ntfy"}});
    let second = json!({"destination":"retired-b","events":["approval"],"request":{"type":"ntfy"}});
    let owner = admin.actor_id.to_string();
    server
        .save("notification_rules", &owner, None, &json!([first, second]))
        .await
        .unwrap();
    let previous = server
        .store
        .get("notification_rules", &owner)
        .await
        .unwrap()
        .unwrap();
    let edit = |rules| json!({"expected_revision":previous.revision,"value":rules});
    let mut changed = second.clone();
    changed["events"] = json!(["turn_failed"]);
    assert_eq!(
        status(&server, Method::PUT, &token, &edit(json!([changed]))).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(&server, Method::PUT, &token, &edit(json!([second, second]))).await,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        status(&server, Method::PUT, &token, &edit(json!([second]))).await,
        StatusCode::OK
    );
    assert_eq!(
        server
            .store
            .get("notification_rules", &owner)
            .await
            .unwrap()
            .unwrap()
            .value,
        json!([second])
    );
}
