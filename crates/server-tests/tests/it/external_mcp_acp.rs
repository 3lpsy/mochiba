use std::collections::{BTreeMap, BTreeSet};

use axum::body::Body;
use axum::http::{Method, Request, StatusCode};
use gatehouse_conversation::{AgentTarget, SwitchRequest, TransferMode, TransferOptions};
use gatehouse_vault::{Access, CredentialAuditQuery, CredentialMetadata, Delivery, UseGrant};
use gatehouse_wire::{
    AcpAgentDescriptor, ActorId, ApprovalPolicy, CommandId, CredentialAuditAction,
    CredentialAuditTargetKind, CredentialOwner, CredentialPurpose, CredentialSubject,
    ExecutionTarget, ExternalMcpServer, ExternalMcpTransport, HarnessKind, HarnessOptions,
    McpEnvCredentialBinding, McpHeaderCredentialBinding, NetworkAccess, RequestId,
    RuntimeConstraints, SessionAction, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest, mcp_header_env_name,
};
use mochiba_accounts::{ApiTokens as _, CreateUser, IssueToken, UserAccounts as _};
use mochiba_conversations::ConversationPreview as _;
use mochiba_gateway::MachineStream as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use mochiba_state::{McpServerCatalog as _, Principal, ServerError, SessionRecord};
use orch_control::{Heartbeat, ServerMessage};
use orch_runtime::SecretString;
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::support::Fixture;

fn sample_stdio_server(cred_id: &str) -> ExternalMcpServer {
    ExternalMcpServer {
        id: "git-mcp".into(),
        name: "Git MCP".into(),
        description: "Local git tool".into(),
        transport: ExternalMcpTransport::Stdio {
            command: "/usr/local/bin/git-mcp".into(),
            args: vec!["--read-only".into()],
        },
        env_credentials: vec![McpEnvCredentialBinding {
            env_name: "GITHUB_TOKEN".into(),
            credential_id: cred_id.into(),
        }],
        header_credentials: Vec::new(),
        enabled: true,
        approved: false,
        allowed_tools: vec!["git_status".into()],
        denied_tools: vec!["git_push".into()],
        timeout_seconds: 30,
    }
}

fn sample_http_server(cred_id: &str) -> ExternalMcpServer {
    ExternalMcpServer {
        id: "linear-mcp".into(),
        name: "Linear MCP".into(),
        description: "Linear issue tracker".into(),
        transport: ExternalMcpTransport::StreamableHttp {
            url: "https://mcp.linear.example.com/mcp".into(),
        },
        env_credentials: Vec::new(),
        header_credentials: vec![McpHeaderCredentialBinding {
            header_name: "Authorization".into(),
            credential_id: cred_id.into(),
            value_prefix: Some("Bearer ".into()),
        }],
        enabled: true,
        approved: false,
        allowed_tools: vec!["list_issues".into()],
        denied_tools: Vec::new(),
        timeout_seconds: 45,
    }
}

#[allow(clippy::too_many_arguments)]
async fn store_mcp_secret(
    fixture: &Fixture,
    cred_id: &str,
    server_id: &str,
    env_name: &str,
    secret_value: &str,
    profile_id: gatehouse_wire::ProfileId,
    harnesses: Vec<HarnessKind>,
    grant_actor: ActorId,
) {
    let admin = Access {
        actor_id: fixture.admin.actor_id,
        is_admin: true,
    };
    let meta = CredentialMetadata {
        git: None,
        ai: None,
        id: cred_id.into(),
        label: format!("Secret for {server_id}"),
        owner: CredentialOwner::Server,
        is_active: true,
        allowed_profiles: vec![profile_id],
        allowed_harnesses: harnesses,
        allowed_environment_names: vec![env_name.into()],
        allowed_deliveries: vec![Delivery {
            purpose: CredentialPurpose::McpServer,
            recipient: format!("mcp:{server_id}"),
        }],
    };
    let record = fixture
        .vault
        .put(admin, meta, SecretString::new(secret_value), None)
        .await
        .unwrap();
    fixture
        .vault
        .grant(
            admin,
            cred_id,
            UseGrant {
                subject: CredentialSubject::User(grant_actor),
                is_active: true,
                expires_at_unix_seconds: None,
            },
            record.revision,
        )
        .await
        .unwrap();
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn external_mcp_http_crud_rbac_approval_and_conflict_guards() {
    let fixture = Fixture::new().await;
    let admin_token = "b".repeat(64);
    let user_actor = ActorId::new();
    let user_principal = Principal {
        actor_id: user_actor,
        is_admin: false,
        profiles: [fixture.profile.id].into(),
        targets: ["local".into()].into(),
    };
    fixture
        .server
        .create_user(
            &fixture.admin,
            CreateUser {
                principal: user_principal.clone(),
                username: "dev-user".into(),
                password: None,
            },
        )
        .await
        .unwrap();
    let user_token = fixture
        .server
        .issue_token(
            &fixture.admin,
            IssueToken {
                principal: user_principal.clone(),
                expires_at: mochiba_state::now() + 3600,
            },
        )
        .await
        .unwrap();

    store_mcp_secret(
        &fixture,
        "cred_gh",
        "git-mcp",
        "GITHUB_TOKEN",
        "ghp_super_secret_123",
        fixture.profile.id,
        vec![HarnessKind::Claude],
        fixture.admin.actor_id,
    )
    .await;

    let app = mochiba_router::router(fixture.server.clone());
    let server = sample_stdio_server("cred_gh");

    // 1. PUT with path id != body id -> 400 Bad Request.
    let mismatch = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/mcp-servers/other-id")
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "expected_revision": null, "value": server }))
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);

    // 2. Non-admin mutation rejected with 403 Forbidden.
    let forbidden = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/mcp-servers/git-mcp")
                .header("authorization", format!("Bearer {user_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "expected_revision": null, "value": server }))
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);

    // 3. Admin creates server via HTTP PUT.
    let created = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::PUT)
                .uri("/api/v1/mcp-servers/git-mcp")
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "expected_revision": null, "value": server }))
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(created.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(created.into_body(), 65_536)
            .await
            .unwrap(),
    )
    .unwrap();
    let rev1 = body["revision"].as_u64().unwrap();
    assert_eq!(body["value"]["approved"], false);

    // 4. Non-admin cannot see unapproved/unallowlisted server.
    let non_admin_list = fixture
        .server
        .list_mcp_servers(&user_principal)
        .await
        .unwrap();
    assert!(non_admin_list.is_empty());

    // 5. Explicit approve via POST /approve.
    let approved = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/api/v1/mcp-servers/git-mcp/approve")
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "expected_revision": rev1, "approved": true }))
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(approved.status(), StatusCode::OK);
    let body: Value = serde_json::from_slice(
        &axum::body::to_bytes(approved.into_body(), 65_536)
            .await
            .unwrap(),
    )
    .unwrap();
    let rev2 = body["revision"].as_u64().unwrap();
    assert_eq!(body["value"]["approved"], true);

    // 6. Editing transport invalidates `approved`.
    let mut mutated = sample_stdio_server("cred_gh");
    mutated.approved = true;
    mutated.transport = ExternalMcpTransport::Stdio {
        command: "/usr/local/bin/git-mcp-v2".into(),
        args: Vec::new(),
    };
    let updated = fixture
        .server
        .put_mcp_server(&fixture.admin, Some(rev2), mutated)
        .await
        .unwrap();
    assert!(!updated.value.approved);

    // Re-approve and bind to profile -> non-admin can now list it, and delete returns 409 Conflict!
    let reapproved = fixture
        .server
        .approve_mcp_server(&fixture.admin, "git-mcp", updated.revision, true)
        .await
        .unwrap();
    let mut profile = fixture.profile.clone();
    profile.allowed_mcp_server_ids.insert("git-mcp".into());
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), profile.clone())
        .await
        .unwrap();
    assert_eq!(
        fixture
            .server
            .list_mcp_servers(&user_principal)
            .await
            .unwrap()
            .len(),
        1
    );
    let del_conflict = app
        .clone()
        .oneshot(
            Request::builder()
                .method(Method::DELETE)
                .uri("/api/v1/mcp-servers/git-mcp")
                .header("authorization", format!("Bearer {admin_token}"))
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&json!({ "expected_revision": reapproved.revision }))
                        .unwrap(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_conflict.status(), StatusCode::CONFLICT);
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn external_mcp_session_launch_leases_audit_and_network_gating() {
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("mcp-worker").await;
    let (_, machine): (_, mochiba_state::Machine) = fixture
        .server
        .document("machines", &runner.id)
        .await
        .unwrap();
    let conn_id = RequestId::new();
    fixture
        .server
        .accept_hello(
            &runner.id,
            &machine.fingerprint,
            conn_id,
            Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: BTreeMap::default(),
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 4,
            },
            0,
            runner.epoch,
        )
        .await
        .unwrap();

    let raw_secret = "lin_api_ultra_secret_value_999";
    store_mcp_secret(
        &fixture,
        "cred_linear",
        "linear-mcp",
        &mcp_header_env_name("Authorization"),
        raw_secret,
        fixture.profile.id,
        vec![HarnessKind::Claude],
        fixture.admin.actor_id,
    )
    .await;

    let saved = fixture
        .server
        .put_mcp_server(&fixture.admin, None, sample_http_server("cred_linear"))
        .await
        .unwrap();

    // Attach unapproved server to profile -> session start must fail closed with Forbidden!
    let mut profile = fixture.profile.clone();
    profile.allowed_mcp_server_ids.insert("linear-mcp".into());
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), profile.clone())
        .await
        .unwrap();

    let make_envelope = |session_id: SessionId, network: NetworkAccess| StartSessionEnvelope {
        actor_id: fixture.admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: fixture.admin.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/app".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::Untrusted,
                allowed_approval_policies: [ApprovalPolicy::Untrusted].into(),
                runtime: RuntimeConstraints {
                    network,
                    ..Default::default()
                },
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::SendInput,
                SessionAction::Terminate,
            ]
            .into(),
        },
    };

    let unapproved_err = fixture
        .server
        .start_session(
            &fixture.admin,
            &runner.id,
            make_envelope(SessionId::new(), NetworkAccess::Unrestricted),
        )
        .await
        .unwrap_err();
    assert!(matches!(unapproved_err, ServerError::Forbidden));

    // Approve server, then test NetworkAccess::Disabled fails closed for HTTP MCP.
    fixture
        .server
        .approve_mcp_server(&fixture.admin, "linear-mcp", saved.revision, true)
        .await
        .unwrap();
    profile.runtime.network = NetworkAccess::Disabled;
    fixture
        .server
        .put_profile(&fixture.admin, Some(2), profile.clone())
        .await
        .unwrap();
    let net_err = fixture
        .server
        .start_session(
            &fixture.admin,
            &runner.id,
            make_envelope(SessionId::new(), NetworkAccess::Disabled),
        )
        .await
        .unwrap_err();
    assert!(matches!(net_err, ServerError::Forbidden));

    // Restore Unrestricted network -> session start mints lease, emits ServerMessage::Start with zero secrets!
    profile.runtime.network = NetworkAccess::Unrestricted;
    fixture
        .server
        .put_profile(&fixture.admin, Some(3), profile.clone())
        .await
        .unwrap();
    let session_id = SessionId::new();
    fixture
        .server
        .start_session(
            &fixture.admin,
            &runner.id,
            make_envelope(session_id, NetworkAccess::Unrestricted),
        )
        .await
        .unwrap();

    // Verify stored SessionRecord and assignment contain zero raw secret values.
    let session_doc = fixture
        .server
        .store
        .get("sessions", &session_id.to_string())
        .await
        .unwrap()
        .unwrap();
    let session_json = serde_json::to_string(&session_doc.value).unwrap();
    assert!(!session_json.contains(raw_secret));
    let session_record: SessionRecord = serde_json::from_value(session_doc.value).unwrap();
    assert_eq!(session_record.external_mcp_servers.len(), 1);
    assert_eq!(session_record.external_mcp_credential_requests.len(), 1);

    let assignments = fixture.server.store.list("assignments", 10).await.unwrap();
    let assignment_json = serde_json::to_string(&assignments[0].value).unwrap();
    assert!(!assignment_json.contains(raw_secret));
    let msg: ServerMessage = serde_json::from_value(assignments[0].value.clone()).unwrap();
    let ServerMessage::Start {
        external_mcp_servers,
        ..
    } = msg
    else {
        panic!("expected Start assignment");
    };
    assert_eq!(external_mcp_servers.len(), 1);
    let lease = &external_mcp_servers[0].header_leases[0].lease;
    assert_eq!(lease.purpose, CredentialPurpose::McpServer);
    assert_eq!(lease.recipient, "mcp:linear-mcp");
    assert_eq!(lease.environment_name, "MCP_HEADER_AUTHORIZATION");

    // Redeem the lease as the authenticated orchestrator and verify Vault audit contains zero secrets.
    let redeemed = fixture.vault.redeem(&runner.id, lease).await.unwrap();
    assert_eq!(redeemed.expose_secret(), raw_secret);

    let audit = fixture
        .vault
        .list_audit(
            Access {
                actor_id: fixture.admin.actor_id,
                is_admin: true,
            },
            CredentialAuditQuery {
                target_kind: Some(CredentialAuditTargetKind::McpServer),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(
        audit
            .items
            .iter()
            .any(|r| r.action == CredentialAuditAction::McpServerSaved)
    );
    assert!(
        audit
            .items
            .iter()
            .any(|r| r.action == CredentialAuditAction::McpServerApproved)
    );
    assert!(
        audit
            .items
            .iter()
            .any(|r| r.action == CredentialAuditAction::McpServerInjected)
    );
    let audit_json = serde_json::to_string(&audit).unwrap();
    assert!(!audit_json.contains(raw_secret));
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn acp_profile_machine_admission_and_conversation_switching() {
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("acp-worker").await;

    // 1. Profile with HarnessKind::Acp and empty acp_agent_ids is rejected.
    let mut bad_profile = fixture.profile.clone();
    bad_profile.harnesses.insert(HarnessKind::Acp);
    assert!(matches!(
        fixture
            .server
            .put_profile(&fixture.admin, Some(1), bad_profile.clone())
            .await,
        Err(ServerError::Invalid)
    ));

    // 2. Allowlist "cursor" on profile (and enable CreateFiles for conversation switch preview).
    bad_profile.acp_agent_ids.insert("cursor".into());
    bad_profile
        .allowed_actions
        .insert(SessionAction::CreateFiles);
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), bad_profile.clone())
        .await
        .unwrap();

    // 3. Machine heartbeat without "cursor" rejects ACP session start with Unavailable (503).
    let conn_id = RequestId::new();
    let (_, acp_machine): (_, mochiba_state::Machine) = fixture
        .server
        .document("machines", &runner.id)
        .await
        .unwrap();
    let fp = acp_machine.fingerprint;
    fixture
        .server
        .accept_hello(
            &runner.id,
            &fp,
            conn_id,
            Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: BTreeMap::default(),
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 4,
            },
            0,
            runner.epoch,
        )
        .await
        .unwrap();

    let acp_envelope = |agent_id: &str| StartSessionEnvelope {
        actor_id: fixture.admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: fixture.admin.actor_id,
            profile_id: bad_profile.id,
            harness: HarnessKind::Acp,
            workspace: "/workspace/app".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::Untrusted,
                allowed_approval_policies: [ApprovalPolicy::Untrusted].into(),
                acp_agent_id: Some(agent_id.into()),
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::SendInput,
                SessionAction::Terminate,
            ]
            .into(),
        },
    };

    // Unallowlisted ACP agent -> Forbidden.
    assert!(matches!(
        fixture
            .server
            .start_session(&fixture.admin, &runner.id, acp_envelope("kiro"))
            .await,
        Err(ServerError::Forbidden)
    ));
    // Allowlisted ACP agent not advertised by machine -> Unavailable.
    assert!(matches!(
        fixture
            .server
            .start_session(&fixture.admin, &runner.id, acp_envelope("cursor"))
            .await,
        Err(ServerError::Unavailable)
    ));

    // 4. Machine advertises "cursor" -> ACP session start succeeds!
    fixture
        .server
        .heartbeat(
            &runner.id,
            conn_id,
            Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: BTreeMap::default(),
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::new(),
                acp_agents: vec![AcpAgentDescriptor {
                    id: "cursor".into(),
                    label: "Cursor Agent".into(),
                }],
                capacity: 4,
            },
        )
        .await
        .unwrap();

    // Start a Claude session first, then preview switching it to Generic ACP (account_id: None)!
    let claude_id = SessionId::new();
    fixture
        .server
        .start_session(
            &fixture.admin,
            &runner.id,
            StartSessionEnvelope {
                actor_id: fixture.admin.actor_id,
                idempotency_key: CommandId::new(),
                request: StartSessionRequest {
                    session_id: claude_id,
                    owner_id: fixture.admin.actor_id,
                    profile_id: bad_profile.id,
                    harness: HarnessKind::Claude,
                    workspace: "/workspace/app".into(),
                    execution: ExecutionTarget::Local {
                        identity: SessionIdentity::Daemon,
                    },
                    options: HarnessOptions {
                        approval_policy: ApprovalPolicy::Untrusted,
                        allowed_approval_policies: [ApprovalPolicy::Untrusted].into(),
                        ..Default::default()
                    },
                    assets: Vec::new(),
                    allowed_actions: [
                        SessionAction::Start,
                        SessionAction::Observe,
                        SessionAction::SendInput,
                        SessionAction::CreateFiles,
                        SessionAction::Terminate,
                    ]
                    .into(),
                },
            },
        )
        .await
        .unwrap();
    // Mark session ready so preview_switch sees an idle conversation.
    fixture
        .server
        .assignment_result(&runner.id, conn_id, 1, true, None)
        .await
        .unwrap();
    let (doc, mut rec): (_, SessionRecord) = fixture
        .server
        .document("sessions", &claude_id.to_string())
        .await
        .unwrap();
    rec.status = "ready".into();
    fixture
        .server
        .save("sessions", &claude_id.to_string(), Some(doc.revision), &rec)
        .await
        .unwrap();

    let transfer = TransferOptions {
        mode: TransferMode::Recent,
        max_input_tokens: 16_384,
        reserve_tokens: 4_096,
        handoff_note: String::new(),
    };
    // Switching to ACP with an account_id is rejected.
    let bad_switch = SwitchRequest {
        target: AgentTarget {
            harness: HarnessKind::Acp,
            acp_agent_id: Some("cursor".into()),
            account_id: Some("unexpected-account".into()),
            model: None,
        },
        transfer: transfer.clone(),
    };
    assert!(matches!(
        fixture
            .server
            .preview_switch(&fixture.admin, claude_id, &bad_switch)
            .await,
        Err(ServerError::Invalid)
    ));

    // Switching to ACP with account_id: None succeeds and carries acp_agent_id.
    let ok_switch = SwitchRequest {
        target: AgentTarget {
            harness: HarnessKind::Acp,
            acp_agent_id: Some("cursor".into()),
            account_id: None,
            model: None,
        },
        transfer,
    };
    let preview = fixture
        .server
        .preview_switch(&fixture.admin, claude_id, &ok_switch)
        .await
        .unwrap();
    assert_eq!(preview.target.harness, HarnessKind::Acp);
    assert_eq!(preview.target.acp_agent_id.as_deref(), Some("cursor"));
    assert_eq!(preview.target.account_id, None);
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn external_mcp_put_cannot_self_approve_and_preparing_retry_rechecks_revocation() {
    let fixture = Fixture::new().await;
    let runner = fixture.enroll("retry-worker").await;
    let (_, machine): (_, mochiba_state::Machine) = fixture
        .server
        .document("machines", &runner.id)
        .await
        .unwrap();
    fixture
        .server
        .accept_hello(
            &runner.id,
            &machine.fingerprint,
            RequestId::new(),
            Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: BTreeMap::default(),
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 4,
            },
            0,
            runner.epoch,
        )
        .await
        .unwrap();

    store_mcp_secret(
        &fixture,
        "cred_retry",
        "git-mcp",
        "GITHUB_TOKEN",
        "ghp_retry_secret",
        fixture.profile.id,
        vec![HarnessKind::Claude],
        fixture.admin.actor_id,
    )
    .await;

    // 1. PUT cannot create an already-approved server or elevate approved=false -> true.
    let mut create_req = sample_stdio_server("cred_retry");
    create_req.approved = true;
    let created = fixture
        .server
        .put_mcp_server(&fixture.admin, None, create_req.clone())
        .await
        .unwrap();
    assert!(!created.value.approved);

    let elevated = fixture
        .server
        .put_mcp_server(&fixture.admin, Some(created.revision), create_req)
        .await
        .unwrap();
    assert!(!elevated.value.approved);

    // 2. Explicit POST /approve approves it; widening tool allowlist resets approved to false.
    let approved = fixture
        .server
        .approve_mcp_server(&fixture.admin, "git-mcp", elevated.revision, true)
        .await
        .unwrap();
    assert!(approved.value.approved);

    let mut widened = approved.value.clone();
    widened.allowed_tools.push("git_commit".into());
    let after_widen = fixture
        .server
        .put_mcp_server(&fixture.admin, Some(approved.revision), widened)
        .await
        .unwrap();
    assert!(!after_widen.value.approved);

    // 3. Re-approve, bind to profile, seed a "preparing" session record, revoke approval, and verify retry fails closed!
    let reapproved = fixture
        .server
        .approve_mcp_server(&fixture.admin, "git-mcp", after_widen.revision, true)
        .await
        .unwrap();
    let mut profile = fixture.profile.clone();
    profile.allowed_mcp_server_ids.insert("git-mcp".into());
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), profile.clone())
        .await
        .unwrap();

    let session_id = SessionId::new();
    let envelope = StartSessionEnvelope {
        actor_id: fixture.admin.actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: fixture.admin.actor_id,
            profile_id: profile.id,
            harness: HarnessKind::Claude,
            workspace: "/workspace/app".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                approval_policy: ApprovalPolicy::Untrusted,
                allowed_approval_policies: [ApprovalPolicy::Untrusted].into(),
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate].into(),
        },
    };
    let preparing = SessionRecord {
        id: session_id,
        owner_id: fixture.admin.actor_id,
        machine_id: runner.id.clone(),
        start: envelope.clone(),
        status: "preparing".into(),
        failure_reason: None,
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: None,
        credential_requests: Vec::new(),
        profile_credential_requests: Vec::new(),
        remote_assets: Vec::new(),
        remote_asset_credential_requests: Vec::new(),
        external_mcp_servers: vec![reapproved.value.clone()],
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
        owner_auth_epoch: None,
        egress_placement: gatehouse_wire::EgressPlacement::default(),
        egress_credential_ids: Vec::new(),
    };
    fixture
        .server
        .save("sessions", &session_id.to_string(), None, &preparing)
        .await
        .unwrap();

    // Revoke approval before the retry arrives.
    fixture
        .server
        .approve_mcp_server(&fixture.admin, "git-mcp", reapproved.revision, false)
        .await
        .unwrap();

    let retry_err = fixture
        .server
        .start_session(&fixture.admin, &runner.id, envelope)
        .await
        .unwrap_err();
    assert!(matches!(retry_err, ServerError::Forbidden));
}
