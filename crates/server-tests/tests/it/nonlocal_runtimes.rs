use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::{
    ExecutionTarget, HarnessKind, RequestId, RuntimeBackend, RuntimeCapability, SessionAction,
    SessionId, StartSessionEnvelope, StartSessionRequest, TerminalOperation, TerminalRequest,
};
use gatehouse_workspace::{
    AcquisitionRoute, Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceAccess,
    WorkspaceSource,
};
use mochiba_apiclient::ApiClientError;
use mochiba_errors::ServerError;
use mochiba_gateway::MachineStream;
use mochiba_sessions::SessionPolicy;
use mochiba_state::{Machine, SessionRecord};
use mochiba_terminal::{TerminalConnections, TerminalService};
use mochiba_workspaces::{WorkspaceAdmissionService, WorkspaceService};

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn terminal_open_without_pty_capability_returns_http_501_unsupported() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    profile.allowed_actions.insert(SessionAction::Terminal);
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    let machine_id = "k8s-no-pty".to_owned();
    let connection = RequestId::new();
    let _rx = server.attach_terminals(&machine_id, connection).await;
    let machine = Machine {
        id: machine_id.clone(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fp-no-pty".into(),
        capabilities: BTreeSet::from([RuntimeCapability::ProcessExecution]),
        runtime_backend: Some(RuntimeBackend::Kubernetes),
        runtime_report: None,
        workspace_git_origins: vec![],
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: true,
        shared_storage_roots: BTreeMap::new(),
        acp_agents: Vec::new(),
        capacity: 4,
        last_heartbeat: mochiba_state::now(),
        expires_at: mochiba_state::now() + 3_600,
        connection_id: Some(connection),
        runtime_epoch: Some(RequestId::new()),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
        is_draining: false,
        is_revoked: false,
    };
    server
        .save("machines", &machine_id, None, &machine)
        .await
        .unwrap();

    let session_id = SessionId::new();
    let record = SessionRecord {
        id: session_id,
        owner_id: admin.actor_id,
        machine_id,
        start: StartSessionEnvelope {
            actor_id: admin.actor_id,
            idempotency_key: gatehouse_wire::CommandId::new(),
            request: StartSessionRequest {
                session_id,
                owner_id: admin.actor_id,
                profile_id: profile.id,
                harness: HarnessKind::Claude,
                workspace: "/workspace".into(),
                execution: ExecutionTarget::Kubernetes {
                    image: format!("registry.example/agent@sha256:{}", "a".repeat(64)),
                    uid: 10_001,
                    gid: 10_001,
                },
                options: gatehouse_wire::HarnessOptions::default(),
                allowed_actions: profile.allowed_actions.clone(),
                assets: vec![],
            },
        },
        status: "running".into(),
        failure_reason: None,
        last_sequence: 0,
        last_worker_sequence: None,
        started_runtime_epoch: machine.runtime_epoch,
        credential_requests: vec![],
        profile_credential_requests: vec![],
        remote_assets: vec![],
        remote_asset_credential_requests: vec![],
        external_mcp_servers: vec![],
        external_mcp_credential_requests: vec![],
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
    server
        .save("sessions", &session_id.to_string(), None, &record)
        .await
        .unwrap();

    let err = server
        .terminal_command(
            &admin,
            TerminalRequest {
                session_id,
                terminal_id: RequestId::new(),
                request_id: RequestId::new(),
                actor_id: admin.actor_id,
                operation: TerminalOperation::Open {
                    columns: 80,
                    rows: 24,
                },
            },
        )
        .await
        .unwrap_err();
    assert!(matches!(err, ServerError::Unsupported));

    // Verify ServerError::Unsupported -> HTTP 501 -> ApiClientError::Unsupported contract.
    let api_err = ApiClientError::from_status(501);
    assert!(matches!(api_err, ApiClientError::Unsupported));
    assert_eq!(api_err.status(), Some(501));
    assert!(!api_err.is_reported());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn heartbeat_staged_git_capability_propagates_and_enables_nonlocal_git_workspaces() {
    let (_dir, server, admin, _) = mochiba_testkit::fixture().await;
    let mut profile = mochiba_testkit::profile();
    profile.execution = ExecutionTarget::Kubernetes {
        image: format!("registry.example/agent@sha256:{}", "b".repeat(64)),
        uid: 10_001,
        gid: 10_001,
    };
    server
        .put_profile(&admin, None, profile.clone())
        .await
        .unwrap();

    // Register a Kubernetes machine and accept a Heartbeat advertising staged Git support.
    let machine_id = "k8s-staged-git".to_owned();
    let machine = Machine {
        id: machine_id.clone(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: "fp-k8s-git".into(),
        capabilities: BTreeSet::new(),
        runtime_backend: Some(RuntimeBackend::Kubernetes),
        runtime_report: None,
        workspace_git_origins: vec![],
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: BTreeMap::new(),
        acp_agents: Vec::new(),
        capacity: 4,
        last_heartbeat: mochiba_state::now(),
        expires_at: mochiba_state::now() + 3_600,
        connection_id: None,
        runtime_epoch: None,
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
        is_draining: false,
        is_revoked: false,
    };
    server
        .save("machines", &machine_id, None, &machine)
        .await
        .unwrap();

    let connection = RequestId::new();
    server
        .accept_hello(
            &machine_id,
            "fp-k8s-git",
            connection,
            orch_control::Heartbeat {
                orchestrator_id: machine_id.clone(),
                version: "0.3.0".into(),
                capacity: 4,
                capabilities: BTreeSet::from([
                    RuntimeCapability::ProcessExecution,
                    RuntimeCapability::NetworkIsolation,
                    RuntimeCapability::Pty,
                ]),
                runtime_backend: Some(RuntimeBackend::Kubernetes),
                runtime_report: None,
                workspace_git_origins: vec!["https://git.example.test".into()],
                is_workspace_git_credentials_available: true,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: true,
                shared_storage_roots: BTreeMap::new(),
                acp_agents: Vec::new(),
            },
            0,
            RequestId::new(),
        )
        .await
        .unwrap();

    let (_, stored_machine): (_, Machine) = server.document("machines", &machine_id).await.unwrap();
    assert!(stored_machine.supports_staged_git_workspaces);

    // Managed Git workspace is admitted on Kubernetes when supports_staged_git_workspaces is true.
    let git_ws = Workspace {
        id: "k8s-git-ws".into(),
        label: "K8s Git Repo".into(),
        owner_id: admin.actor_id,
        enabled: true,
        allowed_profiles: [profile.id].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Git {
            repository: "https://git.example.test/team/repo.git".into(),
            reference: "main".into(),
            credential_id: None,
            acquisition: AcquisitionRoute::Orchestrator,
            ssh_known_hosts: None,
            ca_pem: None,
        },
        durability: Durability::Scratch,
        placement: PlacementPolicy::Eligible {
            machine_ids: BTreeSet::from([machine_id.clone()]),
        },
        transfer: TransferPolicy::default(),
    };
    server
        .put_workspace(&admin, None, git_ws.clone())
        .await
        .unwrap();
    let admitted = server
        .ensure_workspace_use(&admin, &git_ws.id, &profile)
        .await
        .unwrap();
    assert_eq!(admitted.id, "k8s-git-ws");

    // Borrowed host LocalDirectory stays strictly rejected on non-local targets.
    let local_dir_ws = Workspace {
        id: "k8s-localdir-ws".into(),
        label: "Borrowed Dir".into(),
        owner_id: admin.actor_id,
        enabled: true,
        allowed_profiles: [profile.id].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::LocalDirectory {
            machine_id: machine_id.clone(),
            path: "/workspace/borrowed".into(),
        },
        durability: Durability::Persistent,
        placement: PlacementPolicy::Orchestrator {
            machine_id: machine_id.clone(),
        },
        transfer: TransferPolicy::default(),
    };
    // Borrowed host LocalDirectory stays strictly rejected on non-local targets at both creation and use.
    assert!(matches!(
        server
            .put_workspace(&admin, None, local_dir_ws.clone())
            .await,
        Err(ServerError::Invalid)
    ));
    server
        .save("workspaces", &local_dir_ws.id, None, &local_dir_ws)
        .await
        .unwrap();
    assert!(
        server
            .ensure_workspace_use(&admin, &local_dir_ws.id, &profile)
            .await
            .is_err()
    );
}
