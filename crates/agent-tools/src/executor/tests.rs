use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use async_trait::async_trait;
use deployer::{Backend, Bootstrap, DeployError};
use gatehouse_identity::IdentityAuthority;
use gatehouse_store::Store;
use gatehouse_wire::{
    ActorId, AgentToolKind, AgentToolLimits, AgentToolPolicy, AgentToolRpcRequest,
    AgentToolRpcResponse, ApprovalPolicy, CommandId, CreateCrossSessionGrant,
    CrossSessionPermission, CrossSessionScope, EventEnvelope, ExecutionTarget, HarnessEvent,
    HarnessKind, HarnessOptions, ProfileId, RuntimeConstraints, SessionAction, SessionId,
    SessionIdentity, StartSessionEnvelope, StartSessionRequest, TurnId,
};
use mochiba_agent_tools_store::{
    AgentToolAudit as _, AgentToolContext, AgentToolLineage as _, CrossSessionGrants as _,
};
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, SessionRecord,
    workers::{Registry, Template},
};
use serde_json::json;
use uuid::Uuid;
use wire_workers::{WorkerBackend, WorkerLeaseState, WorkerTemplate};

use crate::AgentToolExecutor;

struct FakeDeployer {
    provisions: Arc<AtomicUsize>,
    destroys: Arc<AtomicUsize>,
}

#[async_trait]
impl Backend for FakeDeployer {
    async fn provision(&self, _id: Uuid, _bootstrap: &Bootstrap) -> Result<(), DeployError> {
        self.provisions.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
    async fn destroy(&self, _id: Uuid) -> Result<(), DeployError> {
        self.destroys.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

async fn setup_server() -> (Gatehouse, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("tempdir");
    let db = format!(
        "sqlite://{}?mode=rwc",
        dir.path().join("db.sqlite").display()
    );
    let store = Store::connect(&db).await.expect("store");
    let authority = Arc::new(
        IdentityAuthority::load_or_create(dir.path().join("ca"), mochiba_state::now()).expect("ca"),
    );
    (Gatehouse::new(store, authority), dir)
}

async fn seed_user(server: &Gatehouse, id: ActorId, profiles: BTreeSet<ProfileId>) -> Principal {
    let principal = Principal {
        actor_id: id,
        is_admin: false,
        profiles,
        targets: BTreeSet::from(["local".into()]),
    };
    let user = serde_json::json!({
        "principal": principal,
        "username": format!("u-{id}"),
        "password_hash": null,
        "enabled": true,
        "auth_epoch": 1
    });
    server
        .save("users", &id.to_string(), None, &user)
        .await
        .unwrap();
    principal
}

async fn seed_profile(server: &Gatehouse, id: ProfileId, agent_tools: AgentToolPolicy) -> Profile {
    let profile = Profile {
        tunnel_ids: BTreeSet::new(),
        id,
        name: "dev".into(),
        harnesses: BTreeSet::from([HarnessKind::Claude, HarnessKind::Codex]),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 16,
        allowed_actions: BTreeSet::from([
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::SendInput,
            SessionAction::BrowseFiles,
            SessionAction::Terminate,
        ]),
        approval_policies: BTreeSet::from([
            ApprovalPolicy::Untrusted,
            ApprovalPolicy::OnRequest,
            ApprovalPolicy::FullAccess,
        ]),
        skill_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: Vec::new(),
        agent_tools,
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
    };
    server
        .save("profiles", &id.to_string(), None, &profile)
        .await
        .unwrap();
    profile
}

async fn seed_machine(server: &Gatehouse, id: &str, profile_id: ProfileId) {
    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        id: id.into(),
        profile_id,
        deployment_id: None,
        fingerprint: "fp".into(),
        expires_at: mochiba_state::now() + 3_600,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: mochiba_state::now(),
        runtime_epoch: None,
        connection_id: None,
        capacity: 16,
        capabilities: BTreeSet::new(),
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    server.save("machines", id, None, &machine).await.unwrap();
}

async fn seed_session(
    server: &Gatehouse,
    id: SessionId,
    owner_id: ActorId,
    profile_id: ProfileId,
    machine_id: &str,
    workspace: &str,
    approval: ApprovalPolicy,
) -> SessionRecord {
    let record = SessionRecord {
        id,
        owner_id,
        machine_id: machine_id.into(),
        start: StartSessionEnvelope {
            idempotency_key: CommandId::new(),
            actor_id: owner_id,
            request: StartSessionRequest {
                session_id: id,
                profile_id,
                owner_id,
                harness: HarnessKind::Claude,
                workspace: workspace.into(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                allowed_actions: BTreeSet::from([
                    SessionAction::Start,
                    SessionAction::Observe,
                    SessionAction::SendInput,
                    SessionAction::BrowseFiles,
                    SessionAction::Terminate,
                ]),
                options: HarnessOptions {
                    approval_policy: approval,
                    allowed_approval_policies: BTreeSet::from([approval]),
                    ..HarnessOptions::default()
                },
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
        pending_network_prompts: BTreeSet::new(),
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
        .save("sessions", &id.to_string(), None, &record)
        .await
        .unwrap();
    record
}

fn make_ctx(
    session_id: SessionId,
    owner: &Principal,
    profile_id: ProfileId,
    policy: AgentToolPolicy,
) -> AgentToolContext {
    AgentToolContext {
        session_id,
        actor_id: owner.actor_id,
        owner_principal: owner.clone(),
        auth_epoch: 0,
        profile_id,
        machine_id: "m1".into(),
        effective_policy: policy,
        token_hash: "00".repeat(32),
        token_expires_at: mochiba_state::now() + 900,
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cross_session_tools_enforce_grants_read_only_and_audit_privacy() {
    let (server, _dir) = setup_server().await;
    let profile_id = ProfileId::new();
    let policy = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
            AgentToolKind::ReadSessionFiles,
            AgentToolKind::SendSessionMessage,
        ]),
        cross_session_scope: CrossSessionScope::None,
        allow_explicit_grants: true,
        ..AgentToolPolicy::default()
    };
    seed_profile(&server, profile_id, policy.clone()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, BTreeSet::from([profile_id])).await;
    let caller = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/caller",
        ApprovalPolicy::OnRequest,
    )
    .await;
    let peer = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/peer",
        ApprovalPolicy::OnRequest,
    )
    .await;

    // Seed an event on peer with a sentinel secret that must never appear in audit logs.
    let sentinel = "SECRET_SENTINEL_DO_NOT_AUDIT_98765";
    let event = EventEnvelope {
        session_id: peer.id,
        sequence: 1,
        emitted_at_unix_ms: mochiba_state::now() * 1000,
        event: HarnessEvent::TextDelta {
            turn_id: TurnId::new(),
            text: format!("hello {sentinel}"),
        },
    };
    server
        .save(
            "session_events",
            &format!("{}-{:020}", peer.id, 1),
            None,
            &event,
        )
        .await
        .unwrap();

    let ctx = make_ctx(caller.id, &owner, profile_id, policy);

    // Without grant, peer is hidden from list and denied on read.
    let list_res = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::ListSessions,
                arguments: json!({}),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult { is_error, content } = list_res else {
        panic!("expected call result");
    };
    assert!(!is_error);
    assert_eq!(content["sessions"].as_array().unwrap().len(), 1);

    let denied_read = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::ReadSessionTranscript,
                arguments: json!({ "session_id": peer.id }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        denied_read,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Grant ReadTranscript only.
    server
        .create_cross_session_grant(
            &owner,
            caller.id,
            CreateCrossSessionGrant {
                target_session_id: peer.id,
                permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
                expires_in_seconds: Some(300),
            },
        )
        .await
        .unwrap();

    let ok_read = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::ReadSessionTranscript,
                arguments: json!({ "session_id": peer.id }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult { is_error, content } = ok_read else {
        panic!("expected result");
    };
    assert!(!is_error);
    assert!(
        content["entries"][0]["text"]
            .as_str()
            .unwrap()
            .contains(sentinel)
    );

    // Write operation on read_session_files is strictly denied.
    let bad_fs = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::ReadSessionFiles,
                arguments: json!({
                    "session_id": caller.id,
                    "operation": "write",
                    "path": "evil.txt"
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        bad_fs,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Sending to self is denied.
    let self_send = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::SendSessionMessage,
                arguments: json!({
                    "session_id": caller.id,
                    "text": sentinel,
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        self_send,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Audit records are metadata-only and never contain sentinel text.
    let audit = server
        .list_agent_tool_audit(&owner, caller.id, None, Some(20))
        .await
        .unwrap();
    assert_eq!(audit.items.len(), 5);
    let serialized = serde_json::to_string(&audit).unwrap();
    assert!(!serialized.contains(sentinel));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn launch_child_enforces_privilege_ceiling_workspace_isolation_and_depth() {
    let (server, _dir) = setup_server().await;
    let profile_id = ProfileId::new();
    let policy = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::LaunchChildSession,
            AgentToolKind::StopChildSession,
        ]),
        allowed_target_profiles: BTreeSet::from([profile_id]),
        max_child_approval_policy: Some(ApprovalPolicy::OnRequest),
        limits: AgentToolLimits {
            max_spawn_depth: 1,
            max_active_children: 1,
            max_total_spawns_per_session: 2,
            ..AgentToolLimits::default()
        },
        ..AgentToolPolicy::default()
    };
    seed_profile(&server, profile_id, policy.clone()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, BTreeSet::from([profile_id])).await;
    let parent = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/parent",
        ApprovalPolicy::Untrusted,
    )
    .await;
    let ctx = make_ctx(parent.id, &owner, profile_id, policy.clone());

    // Attempting FullAccess escalation from Untrusted parent is denied.
    let esc = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/child1",
                    "approval_policy": "full_access"
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        esc,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Overlapping workspace on same machine is rejected.
    let overlap = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/parent/sub"
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        overlap,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Valid child launch succeeds and records lineage.
    let ok = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/child1"
                }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult { is_error, content } = ok else {
        panic!("expected result");
    };
    assert!(!is_error, "unexpected error: {content}");
    let child_id: SessionId = serde_json::from_value(content["session_id"].clone()).unwrap();
    assert!(server.is_descendant_of(parent.id, child_id).await.unwrap());

    // Second child exceeds max_active_children = 1.
    let cap = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/child2"
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        cap,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Child cannot spawn grandchild because spawn_depth == max_spawn_depth (1).
    let child_ctx = make_ctx(child_id, &owner, profile_id, policy);
    let grandchild = server
        .execute_agent_tool_rpc(
            &child_ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/grandchild"
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        grandchild,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn launch_jit_orchestrator_async_provisioning_and_cleanup() {
    use crate::AgentToolManagement as _;
    let (mut server, _dir) = setup_server().await;
    let profile_id = ProfileId::new();
    let policy = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([AgentToolKind::LaunchJitOrchestrator]),
        allowed_worker_templates: BTreeSet::from(["jit-k8s".into()]),
        ..AgentToolPolicy::default()
    };
    seed_profile(&server, profile_id, policy.clone()).await;
    seed_machine(&server, "m1", profile_id).await;
    let provisions = Arc::new(AtomicUsize::new(0));
    let destroys = Arc::new(AtomicUsize::new(0));
    let mut templates = BTreeMap::new();
    templates.insert(
        "jit-k8s".into(),
        Template {
            summary: WorkerTemplate {
                id: "jit-k8s".into(),
                profile_id,
                backend: WorkerBackend::Kubernetes,
                display_provider: None,
                runtime_backend: None,
                placement: None,
                description: None,
                capacity: 2,
                lifetime_seconds: 600,
            },
            config: String::new(),
            fingerprint: "fp1".into(),
            driver: Arc::new(FakeDeployer {
                provisions: Arc::clone(&provisions),
                destroys: Arc::clone(&destroys),
            }),
        },
    );
    server.workers = Arc::new(Registry {
        endpoint: "https://gatehouse.invalid:50051".into(),
        ca: "ca-pem".into(),
        templates,
    });
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, BTreeSet::from([profile_id])).await;
    let parent = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/parent",
        ApprovalPolicy::OnRequest,
    )
    .await;
    let ctx = make_ctx(parent.id, &owner, profile_id, policy);

    let res = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchJitOrchestrator,
                arguments: json!({
                    "template_id": "jit-k8s",
                    "harness": "claude",
                    "wait_for_ready": false,
                    "wait_ready_timeout_secs": 5
                }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult { is_error, content } = res else {
        panic!("expected call result");
    };
    assert!(!is_error, "unexpected error: {content}");
    assert_eq!(content["status"], "provisioning");
    let lease_id: Uuid = serde_json::from_value(content["lease_id"].clone()).unwrap();
    let (_, rec): (_, mochiba_state::workers::Record) = server
        .document("worker_leases", &lease_id.to_string())
        .await
        .unwrap();
    assert!(matches!(
        rec.lease.state,
        WorkerLeaseState::Provisioning | WorkerLeaseState::Enrolling
    ));

    // Provisioning async JIT child is visible in management children AND counted in active children!
    let children = server
        .session_agent_tool_children(&owner, parent.id)
        .await
        .unwrap();
    assert_eq!(children.len(), 1);
    assert_eq!(children[0].status, "provisioning");
    assert_eq!(children[0].template_id.as_deref(), Some("jit-k8s"));

    // Denied template launch records target_template_id in audit log.
    let denied = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchJitOrchestrator,
                arguments: json!({
                    "template_id": "other-tpl",
                    "harness": "claude"
                }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult { is_error, .. } = denied else {
        panic!("expected call result");
    };
    assert!(is_error);
    let audit = server
        .list_agent_tool_audit(&owner, parent.id, None, Some(10))
        .await
        .unwrap();
    assert_eq!(
        audit.items[0].target_template_id.as_deref(),
        Some("other-tpl")
    );
    assert_eq!(
        audit.items[1].target_template_id.as_deref(),
        Some("jit-k8s")
    );
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn concurrent_spawns_respect_quota_and_children_inherit_parent_overrides() {
    use mochiba_agent_tools_store::{AgentToolLineage as _, AgentToolPolicyService as _};

    let (server, _dir) = setup_server().await;
    let profile_id = ProfileId::new();
    let policy = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::LaunchChildSession,
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
        ]),
        allowed_target_profiles: BTreeSet::from([profile_id]),
        limits: gatehouse_wire::AgentToolLimits {
            max_spawn_depth: 3,
            max_active_children: 1,
            max_total_spawns_per_session: 5,
            ..gatehouse_wire::AgentToolLimits::default()
        },
        ..AgentToolPolicy::default()
    };
    seed_profile(&server, profile_id, policy.clone()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, BTreeSet::from([profile_id])).await;
    let parent = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/parent",
        ApprovalPolicy::OnRequest,
    )
    .await;

    // Narrow parent to strip ReadSessionTranscript and cap max_spawn_depth = 1.
    let narrowed = server
        .put_session_agent_tool_override(
            &owner,
            parent.id,
            gatehouse_wire::SessionAgentToolOverride {
                allowed_tools: Some(BTreeSet::from([
                    AgentToolKind::LaunchChildSession,
                    AgentToolKind::ListSessions,
                ])),
                limits: Some(gatehouse_wire::AgentToolLimits {
                    max_spawn_depth: 1,
                    max_active_children: 1,
                    max_total_spawns_per_session: 5,
                    ..gatehouse_wire::AgentToolLimits::default()
                }),
                ..gatehouse_wire::SessionAgentToolOverride::default()
            },
        )
        .await
        .expect("narrow parent");
    let ctx = make_ctx(parent.id, &owner, profile_id, narrowed);

    // Oversized initial_prompt rejected before reserving quota.
    let bad_prompt = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/child-bad",
                    "initial_prompt": "x".repeat(40_000)
                }),
            },
        )
        .await
        .unwrap();
    assert!(matches!(
        bad_prompt,
        AgentToolRpcResponse::CallResult { is_error: true, .. }
    ));

    // Concurrent launches racing max_active_children = 1: exactly one succeeds, one denied!
    let (r1, r2) = tokio::join!(
        server.execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/child-a"
                }),
            },
        ),
        server.execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/child-b"
                }),
            },
        )
    );
    let results = [r1.unwrap(), r2.unwrap()];
    let successes: Vec<_> = results
        .iter()
        .filter_map(|res| match res {
            AgentToolRpcResponse::CallResult {
                is_error: false,
                content,
            } => Some(content),
            _ => None,
        })
        .collect();
    assert_eq!(
        successes.len(),
        1,
        "exactly one concurrent spawn may succeed"
    );
    let child_id: SessionId = serde_json::from_value(successes[0]["session_id"].clone()).unwrap();

    // Verify child inherited parent override (stripped ReadSessionTranscript and depth cap = 1).
    let (_, _, child_eff) = server.effective_agent_tool_policy(child_id).await.unwrap();
    assert!(
        !child_eff
            .allowed_tools
            .contains(&AgentToolKind::ReadSessionTranscript)
    );
    assert_eq!(child_eff.limits.max_spawn_depth, 1);
    let child_lineage = server.session_lineage(child_id).await.unwrap();
    assert_eq!(child_lineage.spawn_depth, 1);
    assert_eq!(child_lineage.inherited_max_spawn_depth, 1);

    // Depth-1 child cannot spawn depth-2 grandchild despite profile ceiling of 3!
    let child_ctx = make_ctx(child_id, &owner, profile_id, child_eff);
    let grandchild = server
        .execute_agent_tool_rpc(
            &child_ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchChildSession,
                arguments: json!({
                    "profile_id": profile_id,
                    "machine_id": "m1",
                    "harness": "claude",
                    "workspace_path": "/workspace/grandchild"
                }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult { is_error, content } = grandchild else {
        panic!("expected call result");
    };
    assert!(is_error);
    assert_eq!(content["code"], "max_spawn_depth");
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn async_jit_enforces_quota_and_aborts_when_parent_stops_mid_provision() {
    use mochiba_agent_tools_store::AgentToolLineage as _;

    let (mut server, _dir) = setup_server().await;
    let profile_id = ProfileId::new();
    let policy = AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([AgentToolKind::LaunchJitOrchestrator]),
        allowed_worker_templates: BTreeSet::from(["jit-k8s".into()]),
        limits: gatehouse_wire::AgentToolLimits {
            max_active_children: 1,
            max_total_spawns_per_session: 5,
            ..gatehouse_wire::AgentToolLimits::default()
        },
        ..AgentToolPolicy::default()
    };
    seed_profile(&server, profile_id, policy.clone()).await;
    seed_machine(&server, "m1", profile_id).await;
    let provisions = Arc::new(AtomicUsize::new(0));
    let destroys = Arc::new(AtomicUsize::new(0));
    let mut templates = BTreeMap::new();
    templates.insert(
        "jit-k8s".into(),
        Template {
            summary: WorkerTemplate {
                id: "jit-k8s".into(),
                profile_id,
                backend: WorkerBackend::Kubernetes,
                display_provider: None,
                runtime_backend: None,
                placement: None,
                description: None,
                capacity: 4,
                lifetime_seconds: 600,
            },
            config: String::new(),
            fingerprint: "fp1".into(),
            driver: Arc::new(FakeDeployer {
                provisions: Arc::clone(&provisions),
                destroys: Arc::clone(&destroys),
            }),
        },
    );
    server.workers = Arc::new(Registry {
        endpoint: "https://gatehouse.invalid:50051".into(),
        ca: "ca-pem".into(),
        templates,
    });
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, BTreeSet::from([profile_id])).await;
    let parent = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/parent",
        ApprovalPolicy::OnRequest,
    )
    .await;
    let ctx = make_ctx(parent.id, &owner, profile_id, policy);

    let first = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchJitOrchestrator,
                arguments: json!({
                    "template_id": "jit-k8s",
                    "harness": "claude",
                    "wait_for_ready": false,
                    "wait_ready_timeout_secs": 5
                }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult {
        is_error: false,
        content,
    } = first
    else {
        panic!("first async jit spawn should succeed");
    };
    let child_id: SessionId = serde_json::from_value(content["session_id"].clone()).unwrap();
    let lease_id: Uuid = serde_json::from_value(content["lease_id"].clone()).unwrap();

    // Second immediate async JIT spawn must be denied by max_active_children = 1!
    let second = server
        .execute_agent_tool_rpc(
            &ctx,
            AgentToolRpcRequest::CallTool {
                tool: AgentToolKind::LaunchJitOrchestrator,
                arguments: json!({
                    "template_id": "jit-k8s",
                    "harness": "claude",
                    "wait_for_ready": false,
                    "wait_ready_timeout_secs": 5
                }),
            },
        )
        .await
        .unwrap();
    let AgentToolRpcResponse::CallResult {
        is_error: true,
        content: err_body,
    } = second
    else {
        panic!("second async jit spawn should be denied");
    };
    assert_eq!(err_body["code"], "max_active_children");

    // Stop parent mid-provision, then mark lease Ready -> background task must NOT launch child!
    let (pdoc, mut prec): (_, SessionRecord) = server
        .document("sessions", &parent.id.to_string())
        .await
        .unwrap();
    prec.status = "stopped".into();
    server
        .save(
            "sessions",
            &parent.id.to_string(),
            Some(pdoc.revision),
            &prec,
        )
        .await
        .unwrap();
    let (ldoc, mut lrec): (_, mochiba_state::workers::Record) = server
        .document("worker_leases", &lease_id.to_string())
        .await
        .unwrap();
    lrec.lease.state = WorkerLeaseState::Ready;
    server
        .save(
            "worker_leases",
            &lease_id.to_string(),
            Some(ldoc.revision),
            &lrec,
        )
        .await
        .unwrap();
    server.changed.notify_waiters();

    // Give the background task a brief moment to react, abort, rollback lineage, and release lease.
    for _ in 0..20 {
        let (_, rec): (_, mochiba_state::workers::Record) = server
            .document("worker_leases", &lease_id.to_string())
            .await
            .unwrap();
        if rec.lease.state == WorkerLeaseState::Releasing {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(
        server
            .store
            .get("sessions", &child_id.to_string())
            .await
            .unwrap()
            .is_none(),
        "stopped parent must not spawn orphaned child"
    );
    assert_eq!(server.count_active_children(parent.id).await.unwrap(), 0);
    let (_, rec): (_, mochiba_state::workers::Record) = server
        .document("worker_leases", &lease_id.to_string())
        .await
        .unwrap();
    assert_eq!(rec.lease.state, WorkerLeaseState::Releasing);
}

#[tokio::test]
async fn read_session_paginates_divergent_message_and_event_sequences_cleanly() {
    use gatehouse_wire::{CommandEnvelope, EventEnvelope, HarnessCommand, HarnessEvent, TurnId};
    use mochiba_conversations::read_bounded_transcript;
    use mochiba_sessions::message_projection;

    let (server, _dir) = setup_server().await;
    let profile_id = ProfileId::new();
    seed_profile(&server, profile_id, AgentToolPolicy::default()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, BTreeSet::from([profile_id])).await;
    let target = seed_session(
        &server,
        SessionId::new(),
        owner_id,
        profile_id,
        "m1",
        "/workspace/transcript",
        ApprovalPolicy::OnRequest,
    )
    .await;

    // Seed messages with high machine-wide sequences (500, 505) and events with low sequences (1..=3).
    let turn1 = TurnId::new();
    let turn2 = TurnId::new();
    for (seq, turn, text) in [(500_u64, turn1, "prompt-1"), (505_u64, turn2, "prompt-2")] {
        let env = CommandEnvelope {
            session_id: target.id,
            actor_id: owner_id,
            command_id: CommandId::new(),
            command: HarnessCommand::SendMessage {
                turn_id: turn,
                text: text.into(),
            },
        };
        let change = message_projection(&env, "m1", seq, Vec::new())
            .unwrap()
            .unwrap();
        server.store.apply(vec![change]).await.unwrap();
    }
    for (seq, turn, text) in [
        (1_u64, turn1, "reply-1a "),
        (2_u64, turn1, "reply-1b"),
        (3_u64, turn2, "reply-2"),
    ] {
        let ev = EventEnvelope {
            session_id: target.id,
            sequence: seq,
            emitted_at_unix_ms: 1_000,
            event: HarnessEvent::TextDelta {
                turn_id: turn,
                text: text.into(),
            },
        };
        server
            .save(
                "session_events",
                &format!("{}-{seq:020}", target.id),
                None,
                &ev,
            )
            .await
            .unwrap();
    }

    // Page 2 entries at a time across the 4 projected rows without skipping or duplicating!
    let p1 = read_bounded_transcript(&server, &owner, target.id, 0, 2, false, 16_384)
        .await
        .unwrap();
    assert_eq!(p1.entries.len(), 2);
    assert!(p1.truncated);
    assert!(p1.entries[0].text.starts_with("prompt-1"));
    assert_eq!(p1.entries[1].text, "reply-1a reply-1b");

    let p2 = read_bounded_transcript(
        &server,
        &owner,
        target.id,
        p1.next_sequence,
        2,
        false,
        16_384,
    )
    .await
    .unwrap();
    assert_eq!(p2.entries.len(), 2);
    assert!(!p2.truncated);
    assert!(p2.entries[0].text.starts_with("prompt-2"));
    assert_eq!(p2.entries[1].text, "reply-2");

    let p3 = read_bounded_transcript(
        &server,
        &owner,
        target.id,
        p2.next_sequence,
        2,
        false,
        16_384,
    )
    .await
    .unwrap();
    assert_eq!(p3.entries.len(), 0);
}
