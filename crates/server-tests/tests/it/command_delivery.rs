use gatehouse_wire::*;
use mochiba_session_commands::SessionCommands;
use mochiba_sessions::SessionCommandDelivery;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};

async fn session(server: &Gatehouse, actor: &Principal) -> SessionRecord {
    let id = SessionId::new();
    let session = SessionRecord {
        id,
        owner_id: actor.actor_id,
        machine_id: "test-runtime".into(),
        start: StartSessionEnvelope {
            actor_id: actor.actor_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: id,
                owner_id: actor.actor_id,
                profile_id: ProfileId::new(),
                harness: HarnessKind::Claude,
                workspace: "/workspace".into(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options: HarnessOptions::default(),
                assets: vec![],
                allowed_actions: [SessionAction::SendInput].into(),
            },
        },
        status: "running".into(),
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        failure_reason: None,
        credential_requests: vec![],
        profile_credential_requests: vec![],
        remote_assets: vec![],
        remote_asset_credential_requests: vec![],
        external_mcp_servers: vec![],
        external_mcp_credential_requests: vec![],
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
    session
}

#[tokio::test]
async fn command_delivery_is_bound_to_session_owner_and_reports_rejection() {
    let (_dir, server, actor, _) = mochiba_testkit::fixture().await;
    let session = session(&server, &actor).await;
    let command = CommandId::new();
    server
        .save(
            "command_assignments",
            &command.to_string(),
            None,
            &(session.id, session.machine_id.clone(), 1u64),
        )
        .await
        .unwrap();
    assert_eq!(
        server
            .command_delivery(&actor, session.id, command)
            .await
            .unwrap(),
        CommandDelivery::Pending
    );
    let mut other = actor.clone();
    other.actor_id = ActorId::new();
    assert!(matches!(
        server.command_delivery(&other, session.id, command).await,
        Err(ServerError::Forbidden)
    ));
    server
        .save(
            "assignment_results",
            "test-runtime-00000000000000000001",
            None,
            &false,
        )
        .await
        .unwrap();
    assert!(matches!(
        server
            .command_delivery(&actor, session.id, command)
            .await
            .unwrap(),
        CommandDelivery::Rejected { .. }
    ));
    let second = session.id;
    let foreign = CommandId::new();
    server
        .save(
            "command_assignments",
            &foreign.to_string(),
            None,
            &(SessionId::new(), session.machine_id.clone(), 1u64),
        )
        .await
        .unwrap();
    assert!(matches!(
        server.command_delivery(&actor, second, foreign).await,
        Err(ServerError::NotFound)
    ));
}

#[tokio::test]
async fn permission_changes_require_both_current_profile_and_original_session_grant() {
    let (_dir, server, actor, _) = mochiba_testkit::fixture().await;
    let session = session(&server, &actor).await;
    let request = &session.start.request;
    let profile = mochiba_state::Profile {
        id: request.profile_id,
        name: "Test".into(),
        harnesses: [HarnessKind::Claude].into(),
        workspace_roots: vec!["/workspace".into()],
        execution: request.execution.clone(),
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 4,
        allowed_actions: [SessionAction::Start, SessionAction::SendInput].into(),
        approval_policies: [ApprovalPolicy::OnRequest, ApprovalPolicy::FullAccess].into(),
        skill_ids: std::collections::BTreeSet::default(),
        tunnel_ids: std::collections::BTreeSet::new(),
        secret_bindings: vec![],
        assets: vec![],
        agent_tools: gatehouse_wire::AgentToolPolicy::default(),
        allowed_mcp_server_ids: std::collections::BTreeSet::new(),
        acp_agent_ids: std::collections::BTreeSet::new(),
    };
    server
        .save("profiles", &profile.id.to_string(), None, &profile)
        .await
        .unwrap();
    let command = CommandEnvelope {
        actor_id: actor.actor_id,
        session_id: session.id,
        command_id: CommandId::new(),
        command: HarnessCommand::SetApprovalPolicy {
            policy: ApprovalPolicy::FullAccess,
        },
    };
    assert!(matches!(
        server.command(&actor, command.clone()).await,
        Err(ServerError::Forbidden)
    ));
    let row = server
        .store
        .get("sessions", &session.id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut granted = session;
    granted
        .start
        .request
        .options
        .allowed_approval_policies
        .insert(ApprovalPolicy::FullAccess);
    server
        .save(
            "sessions",
            &granted.id.to_string(),
            Some(row.revision),
            &granted,
        )
        .await
        .unwrap();
    let row = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap();
    let mut restricted = profile;
    restricted
        .approval_policies
        .remove(&ApprovalPolicy::FullAccess);
    server
        .save(
            "profiles",
            &restricted.id.to_string(),
            Some(row.revision),
            &restricted,
        )
        .await
        .unwrap();
    assert!(matches!(
        server.command(&actor, command).await,
        Err(ServerError::Forbidden)
    ));
}
