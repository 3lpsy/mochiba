use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use gatehouse_wire::{
    ActorId, CommandId, ExecutionTarget, HarnessKind, HarnessOptions, ProfileId, SessionId,
    SessionIdentity, StartSessionEnvelope, StartSessionRequest,
};
use mochiba_accounts::{ApiTokens, UserAccounts};
use mochiba_accounts::{CreateUser, IssueToken};
use mochiba_state::Principal;
use serde_json::{Value, json};
use tower::ServiceExt as _;

async fn call(
    server: &mochiba_state::Gatehouse,
    token: &str,
    method: &str,
    path: &str,
    body: Value,
) -> (StatusCode, Value) {
    let response = mochiba_router::router(server.clone())
        .oneshot(
            Request::builder()
                .method(method)
                .uri(path)
                .header("authorization", format!("Bearer {token}"))
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    let status = response.status();
    let body = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap())
}
#[tokio::test]
async fn ratecard_writes_are_admin_only_versioned_and_archive_prior_prices() {
    let (_dir, server, admin, admin_token) = mochiba_testkit::fixture().await;
    let token = viewer_token(&server, &admin).await;
    let card = json!({"revision":"v1","unit":"compute","rates":[{"category":"input","micro_units_per_token":2}]});
    let write = json!({"expected_revision":null,"value":card});
    assert_eq!(
        call(
            &server,
            &token,
            "PUT",
            "/api/v1/ratecards/internal",
            write.clone()
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    let (status, created) = call(
        &server,
        &admin_token,
        "PUT",
        "/api/v1/ratecards/internal",
        write.clone(),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        call(
            &server,
            &admin_token,
            "PUT",
            "/api/v1/ratecards/internal",
            write
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let update = json!({"expected_revision":created["revision"],"value":{"revision":"v2","unit":"compute","rates":[{"category":"input","micro_units_per_token":3}]}});
    assert_eq!(
        call(
            &server,
            &admin_token,
            "PUT",
            "/api/v1/ratecards/internal",
            update.clone()
        )
        .await
        .0,
        StatusCode::OK
    );
    assert_eq!(
        call(
            &server,
            &admin_token,
            "PUT",
            "/api/v1/ratecards/internal",
            update
        )
        .await
        .0,
        StatusCode::CONFLICT
    );
    let (_, rows) = call(&server, &token, "GET", "/api/v1/ratecards", Value::Null).await;
    assert_eq!(rows[0]["value"]["rates"][0]["micro_units_per_token"], 3);
    let key = format!("internal-{:020}", created["revision"].as_u64().unwrap());
    assert_eq!(
        server
            .store
            .get("ratecard_versions", &key)
            .await
            .unwrap()
            .unwrap()
            .value["revision"],
        "v1"
    );
}
#[tokio::test]
async fn usage_summary_is_owner_only_and_does_not_invent_missing_usage() {
    let (_dir, server, admin, token) = mochiba_testkit::fixture().await;
    let id = SessionId::new();
    let envelope = StartSessionEnvelope {
        actor_id: admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: id,
            owner_id: admin.actor_id,
            profile_id: ProfileId::new(),
            harness: HarnessKind::Claude,
            workspace: "/workspace".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: std::collections::BTreeSet::new(),
        },
    };
    let session = mochiba_state::SessionRecord {
        id,
        owner_id: admin.actor_id,
        machine_id: "machine".into(),
        start: envelope,
        status: "ready".into(),
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        failure_reason: None,
        credential_requests: vec![],
        profile_credential_requests: Vec::new(),
        remote_assets: Vec::new(),
        remote_asset_credential_requests: Vec::new(),
        external_mcp_servers: Vec::new(),
        external_mcp_credential_requests: Vec::new(),
        inline_catalog_asset_count: 0,
        revocation_pending: false,
        revocation_reason: None,
        pending_network_prompts: std::collections::BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch: None,
        egress_placement: gatehouse_wire::EgressPlacement::default(),
        egress_credential_ids: Vec::new(),
    };
    server
        .save("sessions", &id.to_string(), None, &session)
        .await
        .unwrap();
    let path = format!("/api/v1/sessions/{id}/usage/summary");
    let (status, summary) = call(&server, &token, "GET", &path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["coverage"], "unavailable");
    assert_eq!(summary["has_observations"], false);
    assert_eq!(summary["summary"]["coverage"], "unavailable");
    assert_eq!(summary["summary"]["has_observations"], false);
    assert_eq!(summary["summary"]["reports"], 0);
    assert_eq!(summary["summary"]["streams"], json!([]));
    assert!(summary["provider_spend"].is_null());
    let other = Principal {
        actor_id: ActorId::new(),
        ..admin.clone()
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: other.clone(),
                username: "other-usage-admin".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let other_token = server
        .issue_token(
            &admin,
            IssueToken {
                principal: other,
                expires_at: mochiba_state::service::now() + 60,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        call(&server, &other_token, "GET", &path, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
}

async fn viewer_token(server: &mochiba_state::Gatehouse, admin: &Principal) -> String {
    let user = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: std::collections::BTreeSet::new(),
        targets: std::collections::BTreeSet::new(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: user.clone(),
                username: "rate-viewer".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    server
        .issue_token(
            admin,
            IssueToken {
                principal: user,
                expires_at: mochiba_state::service::now() + 60,
            },
        )
        .await
        .unwrap()
}
