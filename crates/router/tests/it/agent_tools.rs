use std::collections::{BTreeMap, BTreeSet};

use axum::http::StatusCode;
use gatehouse_wire::{
    AgentToolKind, AgentToolPolicy, ApprovalPolicy, CommandId, CrossSessionScope, ExecutionTarget,
    HarnessKind, HarnessOptions, ProfileId, RuntimeConstraints, SessionAction, SessionId,
    SessionIdentity, StartSessionEnvelope, StartSessionRequest,
};
use mochiba_agent_tools_store::AgentToolTokens as _;
use mochiba_sessions::SessionPolicy as _;
use mochiba_state::{Machine, Profile, SessionRecord};
use mochiba_testkit::send;
use serde_json::{Value, json};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn agent_tools_http_token_isolation_grants_rpc_and_refresh() {
    let (_dir, server, admin, user_token) = mochiba_testkit::fixture().await;
    let profile = Profile {
        id: ProfileId::new(),
        name: "agent-tools".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::SendInput,
            SessionAction::BrowseFiles,
            SessionAction::Terminate,
        ]
        .into(),
        approval_policies: [ApprovalPolicy::OnRequest].into(),
        skill_ids: BTreeSet::new(),
        tunnel_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: Vec::new(),
        agent_tools: AgentToolPolicy {
            enabled: true,
            allowed_tools: BTreeSet::from([
                AgentToolKind::ListSessions,
                AgentToolKind::ReadSessionTranscript,
            ]),
            cross_session_scope: CrossSessionScope::None,
            allow_explicit_grants: true,
            ..AgentToolPolicy::default()
        },
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
    };
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        id: "m1".into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fp".into(),
        expires_at: mochiba_state::now() + 3_600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: None,
        connection_id: None,
        capacity: 8,
        capabilities: BTreeSet::new(),
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server.save("machines", "m1", None, &machine).await.unwrap();

    let s1_id = SessionId::new();
    let s2_id = SessionId::new();
    for (id, ws) in [(s1_id, "/workspace/a"), (s2_id, "/workspace/b")] {
        let rec = SessionRecord {
            id,
            owner_id: admin.actor_id,
            machine_id: "m1".into(),
            start: StartSessionEnvelope {
                idempotency_key: CommandId::new(),
                actor_id: admin.actor_id,
                request: StartSessionRequest {
                    session_id: id,
                    profile_id: profile.id,
                    owner_id: admin.actor_id,
                    harness: HarnessKind::Claude,
                    workspace: ws.into(),
                    execution: ExecutionTarget::Local {
                        identity: SessionIdentity::Daemon,
                    },
                    allowed_actions: profile.allowed_actions.clone(),
                    options: HarnessOptions::default(),
                    assets: Vec::new(),
                },
            },
            status: "ready".into(),
            failure_reason: None,
            last_sequence: 0,
            last_worker_sequence: None,
            started_runtime_epoch: None,
            credential_requests: Vec::new(),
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
            owner_auth_epoch: Some(0),
            egress_placement: gatehouse_wire::EgressPlacement::default(),
            egress_credential_ids: Vec::new(),
        };
        server
            .save("sessions", &id.to_string(), None, &rec)
            .await
            .unwrap();
    }

    let (_, s1): (_, SessionRecord) = server
        .document("sessions", &s1_id.to_string())
        .await
        .unwrap();
    let (grant, change) = server
        .prepare_session_tool_grant(&s1, &profile, None)
        .await
        .unwrap()
        .unwrap();
    server.store.apply(vec![change]).await.unwrap();
    let redeemed = server
        .redeem_session_tool_token("m1", grant.token_grant_id)
        .await
        .unwrap();

    let router = mochiba_router::router(server.clone());
    let user_auth = format!("Bearer {user_token}");
    let tool_auth = format!("Bearer {}", redeemed.token);

    // Token domain isolation: agent-tool token rejected on regular user endpoints!
    let (status, _, _) = send(
        router.clone(),
        "GET",
        "/api/v1/catalog/sessions",
        &[("authorization", tool_auth.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // User token rejected on agent-tool RPC and refresh endpoints!
    let (status, _, _) = send(
        router.clone(),
        "POST",
        "/api/v1/agent-tools/rpc",
        &[("authorization", user_auth.as_str())],
        json!({"method": "list_tools"}),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _, _) = send(
        router.clone(),
        "POST",
        "/api/v1/agent-tools/refresh",
        &[("authorization", user_auth.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    // Agent-tool token succeeds on list_tools and refresh!
    let (status, _, body) = send(
        router.clone(),
        "POST",
        "/api/v1/agent-tools/rpc",
        &[("authorization", tool_auth.as_str())],
        json!({"method": "list_tools"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["tools"].as_array().unwrap().len(), 2);

    let (status, _, refreshed) = send(
        router.clone(),
        "POST",
        "/api/v1/agent-tools/refresh",
        &[("authorization", tool_auth.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let fresh_auth = format!("Bearer {}", refreshed["token"].as_str().unwrap());

    // Management endpoints: grant, list, narrow, audit, revoke.
    let (status, _, _) = send(
        router.clone(),
        "POST",
        &format!("/api/v1/sessions/{s1_id}/agent-tools/grants"),
        &[("authorization", user_auth.as_str())],
        json!({
            "target_session_id": s2_id,
            "permissions": ["read_transcript"],
            "expires_in_seconds": 300
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, list_res) = send(
        router.clone(),
        "POST",
        "/api/v1/agent-tools/rpc",
        &[("authorization", fresh_auth.as_str())],
        json!({"method": "call_tool", "tool": "list_sessions", "arguments": {}}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(list_res["is_error"], false);
    assert_eq!(list_res["content"]["sessions"].as_array().unwrap().len(), 2);

    // Narrow session override to ListSessions only.
    let (status, _, _) = send(
        router.clone(),
        "PATCH",
        &format!("/api/v1/sessions/{s1_id}/agent-tools"),
        &[("authorization", user_auth.as_str())],
        json!({"allowed_tools": ["list_sessions"]}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let (status, _, tools_after) = send(
        router.clone(),
        "POST",
        "/api/v1/agent-tools/rpc",
        &[("authorization", fresh_auth.as_str())],
        json!({"method": "list_tools"}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(tools_after["tools"].as_array().unwrap().len(), 1);

    // Audit endpoint returns the recorded call.
    let (status, _, audit) = send(
        router.clone(),
        "GET",
        &format!("/api/v1/sessions/{s1_id}/agent-tools/audit"),
        &[("authorization", user_auth.as_str())],
        Value::Null,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(audit["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn start_credentials_rejects_cross_user_override_and_leaves_no_orphans() {
    use gatehouse_wire::ActorId;
    use mochiba_accounts::{CreateUser, Login, UserAccounts as _};
    use mochiba_agent_tools_store::AgentToolPolicyService as _;
    use mochiba_state::Principal;

    let (_dir, server, admin, admin_token) = mochiba_testkit::fixture().await;
    let profile = Profile {
        id: ProfileId::new(),
        name: "isolated".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: [
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::SendInput,
            SessionAction::Interrupt,
        ]
        .into(),
        approval_policies: [ApprovalPolicy::OnRequest].into(),
        skill_ids: BTreeSet::new(),
        tunnel_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: Vec::new(),
        agent_tools: AgentToolPolicy {
            enabled: true,
            allowed_tools: BTreeSet::from([
                AgentToolKind::ListSessions,
                AgentToolKind::ReadSessionTranscript,
            ]),
            ..AgentToolPolicy::default()
        },
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
    };
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();
    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        id: "m1".into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fp1".into(),
        expires_at: mochiba_state::now() + 3_600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: None,
        connection_id: None,
        capacity: 8,
        capabilities: BTreeSet::new(),
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server.save("machines", "m1", None, &machine).await.unwrap();

    // Create a second non-admin user ("attacker") with access to the same profile.
    let attacker_id = ActorId::new();
    let attacker_principal = Principal {
        actor_id: attacker_id,
        is_admin: false,
        profiles: [profile.id].into(),
        targets: ["local".into()].into(),
    };
    server
        .create_user(
            &admin,
            CreateUser {
                principal: attacker_principal,
                username: "attacker".into(),
                password: Some("password-123456".into()),
            },
        )
        .await
        .unwrap();
    let attacker_token = server
        .login(Login {
            username: "attacker".into(),
            password: "password-123456".into(),
        })
        .await
        .unwrap();

    let router = mochiba_router::router(server.clone());
    let victim_session = SessionId::new();
    let victim_envelope = StartSessionEnvelope {
        actor_id: admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: victim_session,
            profile_id: profile.id,
            owner_id: admin.actor_id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/victim".into(),
            execution: profile.execution.clone(),
            allowed_actions: profile.allowed_actions.clone(),
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::OnRequest,
                allowed_approval_policies: [ApprovalPolicy::OnRequest].into(),
                ..HarnessOptions::default()
            },
            assets: Vec::new(),
        },
    };
    let (status, _, _) = send(
        router.clone(),
        "POST",
        "/api/v1/machines/m1/sessions-with-credentials",
        &[("authorization", &format!("Bearer {admin_token}"))],
        json!({
            "envelope": victim_envelope,
            "credentials": []
        }),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    // Attacker tries to pass victim's session_id with a disabling agent_tools_override.
    let attack_envelope = StartSessionEnvelope {
        actor_id: attacker_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: victim_session,
            profile_id: profile.id,
            owner_id: attacker_id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/attack".into(),
            execution: profile.execution.clone(),
            allowed_actions: profile.allowed_actions.clone(),
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::OnRequest,
                allowed_approval_policies: [ApprovalPolicy::OnRequest].into(),
                ..HarnessOptions::default()
            },
            assets: Vec::new(),
        },
    };
    let (status, _, _) = send(
        router.clone(),
        "POST",
        "/api/v1/machines/m1/sessions-with-credentials",
        &[("authorization", &format!("Bearer {attacker_token}"))],
        json!({
            "envelope": attack_envelope,
            "credentials": [],
            "agent_tools_override": { "enabled": false }
        }),
    )
    .await;
    assert_ne!(status, StatusCode::OK);
    // Victim's session must NOT have any override persisted!
    assert!(
        server
            .session_agent_tool_override(victim_session)
            .await
            .unwrap()
            .is_none()
    );

    // Failed start on unknown machine must not leave an orphaned override record.
    let failed_session = SessionId::new();
    let failed_envelope = StartSessionEnvelope {
        actor_id: admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: failed_session,
            profile_id: profile.id,
            owner_id: admin.actor_id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/failed".into(),
            execution: profile.execution.clone(),
            allowed_actions: profile.allowed_actions.clone(),
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::OnRequest,
                allowed_approval_policies: [ApprovalPolicy::OnRequest].into(),
                ..HarnessOptions::default()
            },
            assets: Vec::new(),
        },
    };
    let (status, _, _) = send(
        router.clone(),
        "POST",
        "/api/v1/machines/nonexistent/sessions-with-credentials",
        &[("authorization", &format!("Bearer {admin_token}"))],
        json!({
            "envelope": failed_envelope,
            "credentials": [],
            "agent_tools_override": { "allowed_tools": ["list_sessions"] }
        }),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(
        server
            .session_agent_tool_override(failed_session)
            .await
            .unwrap()
            .is_none()
    );
}
