use axum::{
    body::{Body, to_bytes},
    http::{Request, StatusCode},
};
use gatehouse_wire::{
    ActorId, CommandId, CounterMode, CredentialOwner, EventEnvelope, ExecutionTarget, HarnessEvent,
    HarnessKind, HarnessOptions, ProfileId, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest, TokenCounts, TurnId, UsageObservation, UsageSource,
};
use mochiba_accounts::{ApiTokens, CreateUser, IssueToken, UserAccounts};
use mochiba_providers::{Provider, ProviderAccount, ProviderKind, SessionProvider};
use mochiba_state::{Gatehouse, Principal, SessionRecord};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use tower::ServiceExt as _;

async fn call(
    server: &Gatehouse,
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
    let bytes = to_bytes(response.into_body(), 1_000_000).await.unwrap();
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

async fn create_member(
    server: &Gatehouse,
    admin: &Principal,
    username: &str,
) -> (Principal, String) {
    let member = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    server
        .create_user(
            admin,
            CreateUser {
                principal: member.clone(),
                username: username.to_owned(),
                password: None,
            },
        )
        .await
        .unwrap();
    let token = server
        .issue_token(
            admin,
            IssueToken {
                principal: member.clone(),
                expires_at: mochiba_state::service::now() + 300,
            },
        )
        .await
        .unwrap();
    (member, token)
}

async fn save_session(
    server: &Gatehouse,
    owner: ActorId,
    harness: HarnessKind,
    model: Option<&str>,
    binding: Option<&SessionProvider>,
) -> SessionId {
    let id = SessionId::new();
    let envelope = StartSessionEnvelope {
        actor_id: owner,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: id,
            owner_id: owner,
            profile_id: ProfileId::new(),
            harness,
            workspace: "/workspace".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                model: model.map(str::to_owned),
                ..HarnessOptions::default()
            },
            assets: vec![],
            allowed_actions: BTreeSet::new(),
        },
    };
    let record = SessionRecord {
        id,
        owner_id: owner,
        machine_id: "machine-1".into(),
        start: envelope,
        status: "ready".into(),
        last_sequence: 0,
        last_worker_sequence: None,
        failure_reason: None,
        credential_requests: vec![],
        profile_credential_requests: vec![],
        remote_assets: vec![],
        remote_asset_credential_requests: vec![],
        external_mcp_servers: vec![],
        external_mcp_credential_requests: vec![],
        inline_catalog_asset_count: 0,
        started_runtime_epoch: None,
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
        .save("sessions", &id.to_string(), None, &record)
        .await
        .unwrap();
    if let Some(binding) = binding {
        server
            .save("session_providers", &id.to_string(), None, binding)
            .await
            .unwrap();
    }
    id
}

async fn save_usage_event(
    server: &Gatehouse,
    session_id: SessionId,
    sequence: u64,
    emitted_at_unix_ms: u64,
    source: UsageSource,
    input: u64,
    output: u64,
) {
    let turn_id = TurnId::new();
    let envelope = EventEnvelope {
        session_id,
        sequence,
        emitted_at_unix_ms,
        event: HarnessEvent::UsageObserved {
            turn_id,
            observation: UsageObservation {
                source,
                scope_id: turn_id.to_string(),
                epoch: "epoch-1".into(),
                mode: CounterMode::Cumulative,
                is_final: true,
                tokens: TokenCounts {
                    input: Some(input),
                    output: Some(output),
                    ..TokenCounts::default()
                },
            },
        },
    };
    let key = format!("{session_id}-{sequence:020}");
    server
        .save("session_events", &key, None, &envelope)
        .await
        .unwrap();
}

async fn save_provider_and_account(
    server: &Gatehouse,
    provider_id: &str,
    kind: ProviderKind,
    account_id: &str,
    label: &str,
    cred_id: &str,
) -> SessionProvider {
    let provider = Provider {
        endpoints: vec![],
        id: provider_id.to_owned(),
        label: provider_id.to_owned(),
        kind,
        enabled: true,
        models: vec![],
        endpoint: None,
        bedrock: None,
    };
    server
        .save("providers", provider_id, None, &provider)
        .await
        .unwrap();
    let account = ProviderAccount {
        id: account_id.to_owned(),
        label: label.to_owned(),
        provider_id: provider_id.to_owned(),
        owner: CredentialOwner::Server,
        enabled: true,
        credential_id: cred_id.to_owned(),
        allowed_profiles: vec![ProfileId::new()],
    };
    server
        .save("provider_accounts", account_id, None, &account)
        .await
        .unwrap();
    server
        .save(
            "credentials",
            cred_id,
            None,
            &json!({"policy": {"metadata": {"is_active": true}}}),
        )
        .await
        .unwrap();
    SessionProvider {
        account_id: account_id.to_owned(),
        account_revision: 1,
        provider_id: provider_id.to_owned(),
        provider_revision: 1,
        account_label: Some(label.to_owned()),
        provider_kind: Some(kind),
    }
}

async fn install_ratecard(server: &Gatehouse, admin_token: &str) {
    let write = json!({
        "expected_revision": null,
        "value": {
            "revision": "standard-v1",
            "unit": "USD",
            "rates": [
                {"category": "input", "micro_units_per_token": 1000},
                {"category": "output", "micro_units_per_token": 4000}
            ]
        }
    });
    let (status, _) = call(server, admin_token, "PUT", "/api/v1/ratecards/std", write).await;
    assert_eq!(status, StatusCode::OK);
}

async fn seed_mixed_billing_sessions(server: &Gatehouse, admin: &Principal, member: &Principal) {
    let api_binding = save_provider_and_account(
        server,
        "prov-anthropic",
        ProviderKind::AnthropicApi,
        "acct-api",
        "Team API",
        "cred-api",
    )
    .await;
    let ag_binding = save_provider_and_account(
        server,
        "prov-gemini",
        ProviderKind::GeminiApi,
        "acct-gemini",
        "Gemini API",
        "cred-gemini",
    )
    .await;
    let sub_binding = save_provider_and_account(
        server,
        "prov-claude-sub",
        ProviderKind::ClaudeSubscription,
        "acct-sub",
        "Claude Max",
        "cred-sub",
    )
    .await;

    let s1 = save_session(
        server,
        admin.actor_id,
        HarnessKind::Claude,
        Some("claude-sonnet-4"),
        Some(&api_binding),
    )
    .await;
    save_usage_event(
        server,
        s1,
        1,
        1_700_000_001_000,
        UsageSource::Claude,
        100,
        50,
    )
    .await;

    let s2 = save_session(
        server,
        member.actor_id,
        HarnessKind::Antigravity,
        Some("gemini-2.5-pro"),
        Some(&ag_binding),
    )
    .await;
    save_usage_event(
        server,
        s2,
        1,
        1_700_000_005_000,
        UsageSource::Antigravity,
        200,
        100,
    )
    .await;

    let s3 = save_session(
        server,
        member.actor_id,
        HarnessKind::Claude,
        Some("claude-sonnet-4"),
        Some(&sub_binding),
    )
    .await;
    save_usage_event(
        server,
        s3,
        1,
        1_700_000_010_000,
        UsageSource::Claude,
        500,
        250,
    )
    .await;
}

#[tokio::test]
async fn cross_session_report_separates_subscription_from_api_estimates_and_filters() {
    let (_dir, server, admin, admin_token) = mochiba_testkit::fixture().await;
    let (member, _) = create_member(&server, &admin, "alice-report").await;
    install_ratecard(&server, &admin_token).await;
    seed_mixed_billing_sessions(&server, &admin, &member).await;

    let (status, report) = call(
        &server,
        &admin_token,
        "GET",
        "/api/v1/usage/report?ratecard=std",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report["scope"], "organization");
    assert_eq!(report["sessions_matched"], 3);
    assert_eq!(report["coverage"]["observed"], 3);
    assert_eq!(report["api"]["sessions"], 2);
    assert_eq!(report["api"]["tokens"]["input"]["known"], 300);
    assert_eq!(report["api"]["tokens"]["output"]["known"], 150);
    // (300 * 1000) + (150 * 4000) = 900_000 micro-units.
    assert_eq!(report["api"]["estimate"]["known"], 900_000);
    // Subscription session is isolated and never priced with API rate cards.
    assert_eq!(report["subscription"]["sessions"], 1);
    assert_eq!(report["subscription"]["tokens"]["input"]["known"], 500);
    assert_eq!(report["subscription"]["tokens"]["output"]["known"], 250);
    assert!(report["subscription"]["estimate"].is_null());
    assert_eq!(report["by_user"].as_array().unwrap().len(), 2);

    // Filter by harness=antigravity and time window.
    let (status, filtered) = call(
        &server,
        &admin_token,
        "GET",
        "/api/v1/usage/report?harness=antigravity&since=1700000004000&until=1700000006000&ratecard=std",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(filtered["sessions_matched"], 1);
    assert_eq!(filtered["api"]["tokens"]["input"]["known"], 200);
    assert_eq!(filtered["api"]["estimate"]["known"], 600_000);

    // Invalid bounds rejected.
    assert_eq!(
        call(
            &server,
            &admin_token,
            "GET",
            "/api/v1/usage/report?since=200&until=100",
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        call(
            &server,
            &admin_token,
            "GET",
            "/api/v1/usage/report?limit=0",
            Value::Null
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
}

#[tokio::test]
async fn non_admin_usage_report_is_strictly_isolated_and_rejects_other_users() {
    let (_dir, server, admin, _admin_token) = mochiba_testkit::fixture().await;
    let (member, member_token) = create_member(&server, &admin, "bob-isolated").await;

    let shared_binding = save_provider_and_account(
        &server,
        "prov-shared",
        ProviderKind::AnthropicApi,
        "acct-shared",
        "Shared API",
        "cred-shared",
    )
    .await;

    let admin_session = save_session(
        &server,
        admin.actor_id,
        HarnessKind::Claude,
        Some("claude-sonnet-4"),
        Some(&shared_binding),
    )
    .await;
    save_usage_event(
        &server,
        admin_session,
        1,
        1_700_000_001_000,
        UsageSource::Claude,
        9_000,
        1_000,
    )
    .await;

    let member_session = save_session(
        &server,
        member.actor_id,
        HarnessKind::Claude,
        Some("claude-sonnet-4"),
        Some(&shared_binding),
    )
    .await;
    save_usage_event(
        &server,
        member_session,
        1,
        1_700_000_002_000,
        UsageSource::Claude,
        40,
        10,
    )
    .await;

    // Non-admin querying another user gets 403 Forbidden.
    let other_path = format!("/api/v1/usage/report?user_id={}", admin.actor_id);
    assert_eq!(
        call(&server, &member_token, "GET", &other_path, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );
    let random_path = format!("/api/v1/usage/report?user_id={}", ActorId::new());
    assert_eq!(
        call(&server, &member_token, "GET", &random_path, Value::Null)
            .await
            .0,
        StatusCode::FORBIDDEN
    );

    // Non-admin default query (and explicit shared account filter) only returns own sessions.
    let (status, own) = call(
        &server,
        &member_token,
        "GET",
        "/api/v1/usage/report?provider_account_id=acct-shared",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(own["scope"], "self");
    assert_eq!(own["sessions_matched"], 1);
    assert_eq!(own["api"]["tokens"]["input"]["known"], 40);
    assert_eq!(own["by_user"].as_array().unwrap().len(), 1);
    assert_eq!(own["by_user"][0]["user_id"], member.actor_id.to_string());
}

#[tokio::test]
async fn retired_account_and_revoked_credential_preserve_historical_attribution() {
    let (_dir, server, admin, admin_token) = mochiba_testkit::fixture().await;
    let binding = save_provider_and_account(
        &server,
        "prov-retire",
        ProviderKind::AnthropicApi,
        "acct-legacy",
        "Legacy Billing Key",
        "cred-legacy",
    )
    .await;
    let session_id = save_session(
        &server,
        admin.actor_id,
        HarnessKind::Claude,
        Some("claude-opus-4"),
        Some(&binding),
    )
    .await;
    save_usage_event(
        &server,
        session_id,
        1,
        1_700_000_001_000,
        UsageSource::Claude,
        250,
        75,
    )
    .await;

    // Retire the account and deactivate its credential after the session ran.
    let acct_doc = server
        .store
        .get("provider_accounts", "acct-legacy")
        .await
        .unwrap()
        .unwrap();
    let cred_doc = server
        .store
        .get("credentials", "cred-legacy")
        .await
        .unwrap()
        .unwrap();
    server
        .store
        .apply(vec![
            gatehouse_store::Change {
                kind: "provider_accounts".into(),
                id: "acct-legacy".into(),
                expected_revision: Some(acct_doc.revision),
                value: None,
            },
            gatehouse_store::Change {
                kind: "credentials".into(),
                id: "cred-legacy".into(),
                expected_revision: Some(cred_doc.revision),
                value: Some(json!({"policy": {"metadata": {"is_active": false}}})),
            },
        ])
        .await
        .unwrap();

    let (status, report) = call(
        &server,
        &admin_token,
        "GET",
        "/api/v1/usage/report?provider_account_id=acct-legacy",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report["sessions_matched"], 1);
    let account = &report["by_account"][0];
    assert_eq!(account["account_id"], "acct-legacy");
    assert_eq!(account["account_label"], "Legacy Billing Key");
    assert_eq!(account["billing_mode"], "api");
    assert_eq!(account["is_retired"], true);
    assert_eq!(account["tokens"]["input"]["known"], 250);

    // Per-session summary also preserves the snapshotted account label.
    let summary_path = format!("/api/v1/sessions/{session_id}/usage/summary");
    let (status, summary) = call(&server, &admin_token, "GET", &summary_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["account_label"], "Legacy Billing Key");
    assert_eq!(summary["coverage"], "observed");
    assert_eq!(summary["has_observations"], true);
}

#[tokio::test]
async fn zero_event_session_reports_unavailable_coverage_without_fabricating_zero() {
    let (_dir, server, admin, admin_token) = mochiba_testkit::fixture().await;
    install_ratecard(&server, &admin_token).await;
    let binding = save_provider_and_account(
        &server,
        "prov-zero",
        ProviderKind::GeminiApi,
        "acct-zero",
        "Gemini Account",
        "cred-zero",
    )
    .await;
    let session_id = save_session(
        &server,
        admin.actor_id,
        HarnessKind::Antigravity,
        Some("gemini-2.5-flash"),
        Some(&binding),
    )
    .await;

    let summary_path = format!("/api/v1/sessions/{session_id}/usage/summary?ratecard=std");
    let (status, summary) = call(&server, &admin_token, "GET", &summary_path, Value::Null).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(summary["has_observations"], false);
    assert_eq!(summary["coverage"], "unavailable");
    assert_eq!(summary["summary"]["has_observations"], false);
    assert_eq!(summary["summary"]["coverage"], "unavailable");
    assert_eq!(summary["summary"]["reports"], 0);
    assert!(summary["provider_spend"].is_null());

    let (status, report) = call(
        &server,
        &admin_token,
        "GET",
        "/api/v1/usage/report?ratecard=std",
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(report["sessions_matched"], 1);
    assert_eq!(report["coverage"]["unavailable"], 1);
    assert_eq!(report["coverage"]["observed"], 0);
    assert!(report["api"]["tokens"]["input"]["known"].is_null());
    assert!(report["api"]["tokens"]["output"]["known"].is_null());
    assert!(report["api"]["estimate"].is_null());
}
