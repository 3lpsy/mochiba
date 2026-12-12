use axum::http::StatusCode;
use gatehouse_wire::{
    ActorId, ApprovalPolicy, CommandId, ExecutionTarget, HarnessKind, HarnessOptions, ProfileId,
    RequestId, RuntimeConstraints, SessionAction, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest,
};
use mochiba_accounts::UserAccounts;
use mochiba_sessions::SessionPolicy;
use mochiba_state::{Principal, Profile, SessionRecord};
use mochiba_testkit::{fixture, send};
use serde_json::{Value, json};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn catalog_filters_owner_and_profile_and_metadata_checks_revision() {
    let (_dir, server, admin, token) = fixture().await;
    let profile = test_profile();
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let other = ActorId::new();
    let mut owned = SessionId::new();
    for owner in [admin.actor_id, other] {
        let id = SessionId::new();
        if owner == admin.actor_id {
            owned = id;
        }
        let start = StartSessionEnvelope {
            actor_id: owner,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: id,
                owner_id: owner,
                profile_id: profile.id,
                harness: HarnessKind::Claude,
                workspace: "/workspace".into(),
                execution: profile.execution.clone(),
                options: HarnessOptions::default(),
                assets: vec![],
                allowed_actions: [SessionAction::Start].into(),
            },
        };
        let session = SessionRecord {
            id,
            owner_id: owner,
            machine_id: RequestId::new().to_string(),
            start,
            status: "running".into(),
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
    }
    let router = mochiba_router::router(server.clone());
    let bearer = format!("Bearer {token}");
    let headers = [("authorization", bearer.as_str())];
    let (_, _, catalog) = send(
        router.clone(),
        "GET",
        "/api/v1/catalog/sessions",
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(catalog["items"].as_array().unwrap().len(), 1);
    assert_eq!(catalog["items"][0]["value"]["id"], json!(owned));
    assert!(catalog["items"][0]["value"].get("start").is_none());
    let path = format!("/api/v1/sessions/{owned}/metadata");
    let update = json!({"expected_revision":0,"title":"Named session","archived":true});
    assert_eq!(
        send(router.clone(), "PATCH", &path, &headers, update.clone())
            .await
            .0,
        StatusCode::OK
    );
    assert_eq!(
        send(router.clone(), "PATCH", &path, &headers, update)
            .await
            .0,
        StatusCode::CONFLICT
    );
    let (_, _, catalog) = send(
        router.clone(),
        "GET",
        "/api/v1/catalog/sessions",
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(catalog["items"][0]["revision"], 1);
    assert_eq!(catalog["items"][0]["value"]["title"], "Named session");
    let mut restricted: Principal = admin.clone();
    restricted.is_admin = false;
    server
        .set_user(&admin, &admin.actor_id.to_string(), 1, restricted, true)
        .await
        .unwrap();
    let (_, _, catalog) = send(
        router,
        "GET",
        "/api/v1/catalog/profiles",
        &headers,
        Value::Null,
    )
    .await;
    assert_eq!(catalog["items"], json!([]));
}

fn test_profile() -> Profile {
    Profile {
        id: ProfileId::new(),
        name: "allowed".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 1,
        allowed_actions: [SessionAction::Start].into(),
        approval_policies: [ApprovalPolicy::Untrusted].into(),
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    }
}
