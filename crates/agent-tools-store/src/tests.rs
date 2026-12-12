use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use gatehouse_identity::IdentityAuthority;
use gatehouse_store::Store;
use gatehouse_wire::{
    ActorId, AgentToolAuditOutcome, AgentToolKind, AgentToolPolicy, ApprovalPolicy, CommandId,
    CreateCrossSessionGrant, CrossSessionPermission, CrossSessionScope, ExecutionTarget,
    HarnessKind, HarnessOptions, ProfileId, RuntimeConstraints, SessionAction,
    SessionAgentToolOverride, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest,
};
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord};

use crate::{
    AgentToolAudit, AgentToolAuditEntry, AgentToolLineage, AgentToolPolicyService, AgentToolTokens,
    CrossSessionGrants,
};

async fn test_server() -> (Gatehouse, tempfile::TempDir) {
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

async fn seed_user(
    server: &Gatehouse,
    actor_id: ActorId,
    is_admin: bool,
    profile_id: ProfileId,
) -> Principal {
    let principal = Principal {
        actor_id,
        is_admin,
        profiles: BTreeSet::from([profile_id]),
        targets: BTreeSet::from(["local".into()]),
    };
    let user = serde_json::json!({
        "principal": principal,
        "username": format!("user-{actor_id}"),
        "password_hash": null,
        "enabled": true,
        "auth_epoch": 1
    });
    server
        .save("users", &actor_id.to_string(), None, &user)
        .await
        .expect("save user");
    principal
}

async fn seed_profile(
    server: &Gatehouse,
    profile_id: ProfileId,
    agent_tools: AgentToolPolicy,
) -> Profile {
    let profile = Profile {
        tunnel_ids: BTreeSet::new(),
        id: profile_id,
        name: "test".into(),
        harnesses: BTreeSet::from([HarnessKind::Claude]),
        workspace_roots: vec!["/workspace".into()],
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 8,
        allowed_actions: BTreeSet::from([
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::SendInput,
            SessionAction::BrowseFiles,
            SessionAction::Terminate,
        ]),
        approval_policies: BTreeSet::from([ApprovalPolicy::OnRequest, ApprovalPolicy::Untrusted]),
        skill_ids: BTreeSet::new(),
        secret_bindings: Vec::new(),
        assets: Vec::new(),
        agent_tools,
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
    };
    server
        .save("profiles", &profile_id.to_string(), None, &profile)
        .await
        .expect("save profile");
    profile
}

async fn seed_machine(server: &Gatehouse, machine_id: &str, profile_id: ProfileId) {
    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        workspace_git_origins: Vec::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        id: machine_id.into(),
        profile_id,
        deployment_id: None,
        fingerprint: "fp".into(),
        expires_at: mochiba_state::now() + 3600,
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
    server
        .save("machines", machine_id, None, &machine)
        .await
        .expect("save machine");
}

async fn seed_session(
    server: &Gatehouse,
    session_id: SessionId,
    owner_id: ActorId,
    profile_id: ProfileId,
    machine_id: &str,
) -> SessionRecord {
    let record = SessionRecord {
        id: session_id,
        owner_id,
        machine_id: machine_id.into(),
        start: StartSessionEnvelope {
            idempotency_key: CommandId::new(),
            actor_id: owner_id,
            request: StartSessionRequest {
                session_id,
                profile_id,
                owner_id,
                harness: HarnessKind::Claude,
                workspace: "/workspace/a".into(),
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
        pending_network_prompts: BTreeSet::new(),
        has_pending_tool_approval: false,
        pre_approval_status: None,
        parent_session_id: None,
        spawn_depth: 0,
        spawned_by_agent: false,
        owner_auth_epoch: Some(1),
        egress_placement: gatehouse_wire::EgressPlacement::default(),
        egress_credential_ids: Vec::new(),
    };
    server
        .save("sessions", &session_id.to_string(), None, &record)
        .await
        .expect("save session");
    record
}

fn enabled_policy() -> AgentToolPolicy {
    AgentToolPolicy {
        enabled: true,
        allowed_tools: BTreeSet::from([
            AgentToolKind::ListSessions,
            AgentToolKind::ReadSessionTranscript,
            AgentToolKind::ReadSessionFiles,
            AgentToolKind::SendSessionMessage,
            AgentToolKind::LaunchChildSession,
            AgentToolKind::StopChildSession,
        ]),
        cross_session_scope: CrossSessionScope::None,
        allow_explicit_grants: true,
        ..AgentToolPolicy::default()
    }
}

#[tokio::test]
async fn grants_enforce_single_owner_even_for_admins_and_revoke_immediately() {
    let (server, _dir) = test_server().await;
    let profile_id = ProfileId::new();
    seed_profile(&server, profile_id, enabled_policy()).await;
    seed_machine(&server, "m1", profile_id).await;

    let alice_id = ActorId::new();
    let bob_id = ActorId::new();
    let admin_id = ActorId::new();
    let alice = seed_user(&server, alice_id, false, profile_id).await;
    let _bob = seed_user(&server, bob_id, false, profile_id).await;
    let admin = seed_user(&server, admin_id, true, profile_id).await;

    let s1 = seed_session(&server, SessionId::new(), alice_id, profile_id, "m1").await;
    let s2 = seed_session(&server, SessionId::new(), alice_id, profile_id, "m1").await;
    let s_bob = seed_session(&server, SessionId::new(), bob_id, profile_id, "m1").await;

    // Cross-owner grant is forbidden even for admin.
    let err = server
        .create_cross_session_grant(
            &admin,
            s1.id,
            CreateCrossSessionGrant {
                target_session_id: s_bob.id,
                permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
                expires_in_seconds: Some(300),
            },
        )
        .await
        .expect_err("cross-owner grant must fail");
    assert!(matches!(err, ServerError::Forbidden));

    // Same-owner grant succeeds and grants only the specified permission.
    server
        .create_cross_session_grant(
            &alice,
            s1.id,
            CreateCrossSessionGrant {
                target_session_id: s2.id,
                permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
                expires_in_seconds: Some(300),
            },
        )
        .await
        .expect("same-owner grant");

    let (_, _, effective) = server.effective_agent_tool_policy(s1.id).await.unwrap();
    assert!(
        server
            .is_cross_session_authorized(
                &alice,
                &s1,
                &s2,
                &effective,
                CrossSessionPermission::ReadTranscript
            )
            .await
            .unwrap()
    );
    assert!(
        !server
            .is_cross_session_authorized(
                &alice,
                &s1,
                &s2,
                &effective,
                CrossSessionPermission::ReadFiles
            )
            .await
            .unwrap()
    );

    // Revocation takes effect immediately.
    server
        .revoke_cross_session_grant(&alice, s1.id, s2.id)
        .await
        .expect("revoke");
    assert!(
        !server
            .is_cross_session_authorized(
                &alice,
                &s1,
                &s2,
                &effective,
                CrossSessionPermission::ReadTranscript
            )
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn token_redemption_refresh_ancestor_liveness_and_cascading_revocation() {
    let (server, _dir) = test_server().await;
    let profile_id = ProfileId::new();
    let profile = seed_profile(&server, profile_id, enabled_policy()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let _owner = seed_user(&server, owner_id, false, profile_id).await;

    let parent = seed_session(&server, SessionId::new(), owner_id, profile_id, "m1").await;
    let child = seed_session(&server, SessionId::new(), owner_id, profile_id, "m1").await;
    server
        .record_child_lineage(parent.id, child.id, 1, None, None)
        .await
        .expect("lineage");

    let (parent_grant, change) = server
        .prepare_session_tool_grant(&parent, &profile, None)
        .await
        .unwrap()
        .expect("grant");
    server.store.apply(vec![change]).await.unwrap();

    // Wrong machine fails redemption.
    assert!(matches!(
        server
            .redeem_session_tool_token("m2", parent_grant.token_grant_id)
            .await
            .unwrap_err(),
        ServerError::Unauthenticated
    ));

    // First redemption succeeds; replay fails.
    let redeemed = server
        .redeem_session_tool_token("m1", parent_grant.token_grant_id)
        .await
        .expect("redeem");
    assert!(matches!(
        server
            .redeem_session_tool_token("m1", parent_grant.token_grant_id)
            .await
            .unwrap_err(),
        ServerError::Unauthenticated
    ));

    // Bearer refresh rotates token cleanly.
    let ctx = server
        .authenticate_agent_tool_token(&redeemed.token, Some("m1"))
        .await
        .expect("auth");
    let rotated = server
        .refresh_session_tool_token_bearer(&ctx)
        .await
        .expect("refresh");
    assert_ne!(rotated.token, redeemed.token);
    server
        .authenticate_agent_tool_token(&rotated.token, None)
        .await
        .expect("auth rotated");

    // Mint a token for child, then revoke parent tokens -> cascades to child!
    let (child_grant, c_change) = server
        .prepare_session_tool_grant(&child, &profile, None)
        .await
        .unwrap()
        .expect("child grant");
    server.store.apply(vec![c_change]).await.unwrap();
    let child_tok = server
        .redeem_session_tool_token("m1", child_grant.token_grant_id)
        .await
        .expect("child redeem");
    server
        .authenticate_agent_tool_token(&child_tok.token, None)
        .await
        .expect("child valid");

    server
        .revoke_session_tool_tokens(parent.id)
        .await
        .expect("cascade revoke");
    assert!(matches!(
        server
            .authenticate_agent_tool_token(&rotated.token, None)
            .await
            .unwrap_err(),
        ServerError::Unauthenticated
    ));
    assert!(matches!(
        server
            .authenticate_agent_tool_token(&child_tok.token, None)
            .await
            .unwrap_err(),
        ServerError::Unauthenticated
    ));
}

#[tokio::test]
async fn policy_override_narrowing_rate_limit_and_audit() {
    let (server, _dir) = test_server().await;
    let profile_id = ProfileId::new();
    seed_profile(&server, profile_id, enabled_policy()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let owner = seed_user(&server, owner_id, false, profile_id).await;
    let session = seed_session(&server, SessionId::new(), owner_id, profile_id, "m1").await;

    // Widening rejected.
    let err = server
        .put_session_agent_tool_override(
            &owner,
            session.id,
            SessionAgentToolOverride {
                cross_session_scope: Some(CrossSessionScope::SameOwnerAnyProfile),
                ..SessionAgentToolOverride::default()
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ServerError::Forbidden));

    // Narrowing accepted.
    let eff = server
        .put_session_agent_tool_override(
            &owner,
            session.id,
            SessionAgentToolOverride {
                allowed_tools: Some(BTreeSet::from([AgentToolKind::ListSessions])),
                ..SessionAgentToolOverride::default()
            },
        )
        .await
        .expect("narrow");
    assert_eq!(
        eff.allowed_tools,
        BTreeSet::from([AgentToolKind::ListSessions])
    );

    // Rate limit enforcement.
    server
        .check_agent_tool_rate_limit(session.id, 2)
        .await
        .unwrap();
    server
        .check_agent_tool_rate_limit(session.id, 2)
        .await
        .unwrap();
    assert!(matches!(
        server
            .check_agent_tool_rate_limit(session.id, 2)
            .await
            .unwrap_err(),
        ServerError::Conflict
    ));

    // Audit records paginate newest-first.
    server
        .record_agent_tool_audit(AgentToolAuditEntry {
            session_id: session.id,
            actor_id: owner_id,
            tool: AgentToolKind::ListSessions,
            target_session_id: None,
            target_template_id: None,
            target_path: None,
            outcome: AgentToolAuditOutcome::Allowed,
            latency_ms: 4,
        })
        .await
        .unwrap();
    server
        .record_agent_tool_audit(AgentToolAuditEntry {
            session_id: session.id,
            actor_id: owner_id,
            tool: AgentToolKind::ReadSessionFiles,
            target_session_id: None,
            target_template_id: None,
            target_path: Some("README.md".into()),
            outcome: AgentToolAuditOutcome::Denied {
                code: "forbidden".into(),
            },
            latency_ms: 2,
        })
        .await
        .unwrap();

    let page = server
        .list_agent_tool_audit(&owner, session.id, None, Some(10))
        .await
        .unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[0].tool, AgentToolKind::ReadSessionFiles);
    assert_eq!(page.items[1].tool, AgentToolKind::ListSessions);

    // Resetting override with all-None deletes the stored override document.
    let reset = server
        .put_session_agent_tool_override(&owner, session.id, SessionAgentToolOverride::default())
        .await
        .expect("reset override");
    assert_eq!(reset.allowed_tools, enabled_policy().allowed_tools);
    assert!(
        server
            .session_agent_tool_override(session.id)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn auth_epoch_bump_blocks_mtls_and_bearer_refresh_and_sweep_prunes_indices() {
    let (server, _dir) = test_server().await;
    let profile_id = ProfileId::new();
    let profile = seed_profile(&server, profile_id, enabled_policy()).await;
    seed_machine(&server, "m1", profile_id).await;
    let owner_id = ActorId::new();
    let _owner = seed_user(&server, owner_id, false, profile_id).await;
    let session = seed_session(&server, SessionId::new(), owner_id, profile_id, "m1").await;

    let (grant, change) = server
        .prepare_session_tool_grant(&session, &profile, None)
        .await
        .unwrap()
        .expect("grant");
    server.store.apply(vec![change]).await.unwrap();
    let redeemed = server
        .redeem_session_tool_token("m1", grant.token_grant_id)
        .await
        .expect("redeem");
    let ctx = server
        .authenticate_agent_tool_token(&redeemed.token, Some("m1"))
        .await
        .expect("auth");

    // Before auth_epoch bump, mTLS refresh works.
    let refreshed = server
        .refresh_session_tool_token_mtls("m1", session.id)
        .await
        .expect("mtls refresh before bump");
    assert_ne!(refreshed.token, redeemed.token);

    // Bump user.auth_epoch -> both mTLS and bearer refresh must fail closed!
    let user_doc = server
        .store
        .get("users", &owner_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut user_val = user_doc.value;
    user_val["auth_epoch"] = serde_json::json!(2);
    server
        .save(
            "users",
            &owner_id.to_string(),
            Some(user_doc.revision),
            &user_val,
        )
        .await
        .unwrap();

    assert!(matches!(
        server
            .refresh_session_tool_token_mtls("m1", session.id)
            .await
            .unwrap_err(),
        ServerError::Forbidden
    ));
    assert!(matches!(
        server
            .refresh_session_tool_token_bearer(&ctx)
            .await
            .unwrap_err(),
        ServerError::Forbidden
    ));

    // Revoke and sweep -> prunes token docs and deletes empty session index doc.
    server.revoke_session_tool_tokens(session.id).await.unwrap();
    let removed = server.sweep_expired_agent_tool_tokens().await.unwrap();
    assert!(removed >= 2);
    assert!(
        server
            .store
            .get("agent_tool_session_tokens", &session.id.to_string())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn multi_tenant_active_grants_pagination_never_leaks_foreign_cursors() {
    let (server, _dir) = test_server().await;
    let profile_id = ProfileId::new();
    seed_profile(&server, profile_id, enabled_policy()).await;
    seed_machine(&server, "m1", profile_id).await;
    let alice_id = ActorId::new();
    let bob_id = ActorId::new();
    let alice = seed_user(&server, alice_id, false, profile_id).await;
    let bob = seed_user(&server, bob_id, false, profile_id).await;
    let src_alice = seed_session(&server, SessionId::new(), alice_id, profile_id, "m1").await;
    let src_bob = seed_session(&server, SessionId::new(), bob_id, profile_id, "m1").await;

    // Seed 103 active grants for Alice and 25 for Bob.
    let mut bob_session_ids = BTreeSet::new();
    for i in 0..103 {
        let tgt_alice = seed_session(&server, SessionId::new(), alice_id, profile_id, "m1").await;
        server
            .create_cross_session_grant(
                &alice,
                src_alice.id,
                CreateCrossSessionGrant {
                    target_session_id: tgt_alice.id,
                    permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
                    expires_in_seconds: Some(600),
                },
            )
            .await
            .unwrap();
        if i < 25 {
            let tgt_bob = seed_session(&server, SessionId::new(), bob_id, profile_id, "m1").await;
            bob_session_ids.insert(tgt_bob.id.to_string());
            server
                .create_cross_session_grant(
                    &bob,
                    src_bob.id,
                    CreateCrossSessionGrant {
                        target_session_id: tgt_bob.id,
                        permissions: BTreeSet::from([CrossSessionPermission::ReadTranscript]),
                        expires_in_seconds: Some(600),
                    },
                )
                .await
                .unwrap();
        }
    }
    let page1 = server.list_active_grants(&alice, None).await.unwrap();
    assert_eq!(page1.items.len(), 100);
    assert!(page1.items.iter().all(|g| g.owner_id == alice_id));
    let next = page1.next.expect("page1 should have next cursor");
    assert!(next.starts_with(&format!("{}:", src_alice.id)));
    assert!(!bob_session_ids.iter().any(|bid| next.contains(bid)));

    let page2 = server
        .list_active_grants(&alice, Some(&next))
        .await
        .unwrap();
    assert_eq!(page2.items.len(), 3);
    assert!(page2.next.is_none());
    assert!(page2.items.iter().all(|g| g.owner_id == alice_id));

    // list_session_grants paginates past 100/200 docs and returns all 103 active grants.
    let all_alice = server
        .list_session_grants(&alice, src_alice.id)
        .await
        .unwrap();
    assert_eq!(all_alice.len(), 103);
}
