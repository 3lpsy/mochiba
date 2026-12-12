use crate::support::Fixture;
use gatehouse_wire::*;
use mochiba_networking::NetworkService as _;
use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::{SessionAdmission as _, SessionEvents as _, SessionPolicy as _};
use mochiba_state::{Principal, ServerError};
use orch_control::{
    ControlLoop, ControlLoopConfig, ControlNetworkConfig, Heartbeat, SpoolIdentity,
};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessEndpoint, ProcessExit, ProcessInspection, ProcessSignal, RunningProcess, RuntimeError,
    RuntimeIdentity, RuntimeProcessId, RuntimeReconcileOutcome,
};
use orch_testkit::{ProcessScript, ScriptedBackend};
use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::watch;

struct StaticResolver(Vec<IpAddr>);
#[async_trait::async_trait]
impl orch_network::Resolver for StaticResolver {
    async fn resolve(&self, _: &str) -> Result<Vec<IpAddr>, orch_network::NetworkError> {
        Ok(self.0.clone())
    }
}

/// Keeps stdout open after the initial ready line until signaled to exit.
struct HoldOpenBackend(ScriptedBackend);
impl HoldOpenBackend {
    fn new(ready_line: String) -> Self {
        Self(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::stdout_lines([ready_line]).with_wait_until_signaled()],
        ))
    }
}

#[async_trait::async_trait]
impl ExecutionBackend for HoldOpenBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Local
    }
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.0.host_identity(identity).await
    }
    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        let (stop_tx, _) = watch::channel(false);
        Ok(Arc::new(HoldOpenProcess {
            inner: self.0.spawn(spec).await?,
            sent_first: AtomicBool::new(false),
            stop: stop_tx,
        }))
    }
    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        self.0.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.0.destroy(id).await
    }
    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.0.reconcile_runtime(process_id, identity).await
    }
}

struct HoldOpenProcess {
    inner: Arc<dyn RunningProcess>,
    sent_first: AtomicBool,
    stop: watch::Sender<bool>,
}

#[async_trait::async_trait]
impl RunningProcess for HoldOpenProcess {
    fn id(&self) -> &RuntimeProcessId {
        self.inner.id()
    }
    fn persisted_identity(&self) -> PersistedRuntimeIdentity {
        self.inner.persisted_identity()
    }
    fn endpoints(&self) -> &[ProcessEndpoint] {
        self.inner.endpoints()
    }
    async fn write_stdin(&self, bytes: &[u8]) -> Result<(), RuntimeError> {
        self.inner.write_stdin(bytes).await
    }
    async fn close_stdin(&self) -> Result<(), RuntimeError> {
        self.inner.close_stdin().await
    }
    async fn read_stdout(&self) -> Result<Option<bytes::Bytes>, RuntimeError> {
        if self.sent_first.swap(true, Ordering::SeqCst) {
            let mut rx = self.stop.subscribe();
            let _ = rx.wait_for(|stopped| *stopped).await;
            return Ok(None);
        }
        self.inner.read_stdout().await
    }
    async fn read_stderr(&self) -> Result<Option<bytes::Bytes>, RuntimeError> {
        self.inner.read_stderr().await
    }
    async fn signal(&self, signal: ProcessSignal) -> Result<(), RuntimeError> {
        self.stop.send_replace(true);
        self.inner.signal(signal).await
    }
    async fn wait(&self) -> Result<ProcessExit, RuntimeError> {
        self.inner.wait().await
    }
}

struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[tokio::test]
async fn mtls_network_restrictions_prompt_multi_wait_sse_and_authorization() {
    tokio::time::timeout(Duration::from_secs(20), run_journey())
        .await
        .expect("network restrictions journey timed out");
}

#[allow(clippy::too_many_lines)]
async fn run_journey() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut fixture = Fixture::new().await;

    // 1. Local SSE upstream server (for explicit allow-rule streaming verification).
    let sse_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let sse_port = sse_listener.local_addr().unwrap().port();
    let sse_task = tokio::spawn(async move {
        let (mut stream, _) = sse_listener.accept().await.unwrap();
        let mut buf = [0_u8; 4096];
        let _ = stream.read(&mut buf).await.unwrap();
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .unwrap();
        stream.write_all(b"b\r\ndata: ok-1\n\r\n").await.unwrap();
        stream.flush().await.unwrap();
        stream
            .write_all(b"b\r\ndata: ok-2\n\r\n0\r\n\r\n")
            .await
            .unwrap();
        stream.flush().await.unwrap();
    });

    // 2. Create a Prompt-mode policy allowing explicit 127.0.0.1:sse_port for SSE while prompting public hosts.
    fixture
        .server
        .put_network_policy(
            &fixture.admin,
            None,
            NetworkPolicyDefinition {
                id: "prompt-egress".into(),
                label: "Prompted egress".into(),
                enabled: true,
                mode: NetworkPolicyMode::Prompt,
                allow: vec![NetworkRule {
                    destination: DestinationPattern::Ip {
                        address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    },
                    protocol: ServiceProtocol::Http,
                    ports: vec![sse_port],
                }],
                deny: vec![],
                tls: TlsInspection::Passthrough,
                rules: vec![],
                placement: gatehouse_wire::EgressPlacement::Auto,
                socks5_enabled: false,
                websocket_enabled: false,
                upstream_proxy: None,
                audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                upstream_ca_pems: vec![],
            },
        )
        .await
        .unwrap();

    let profile_rev = fixture
        .server
        .store
        .get("profiles", &fixture.profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture
        .profile
        .allowed_actions
        .insert(SessionAction::RespondApproval);
    fixture.profile.runtime.network = NetworkAccess::Policy {
        id: "prompt-egress".into(),
        revision: 1,
    };
    fixture
        .server
        .put_profile(&fixture.admin, Some(profile_rev), fixture.profile.clone())
        .await
        .unwrap();

    // 3. Enroll orchestrator advertising HttpPolicy + DnsPolicy and wire ControlLoop + PolicyProxy.
    let runner = fixture.enroll("net-orch").await;
    let claude_ready = serde_json::json!({
        "type": "system",
        "subtype": "init",
        "session_id": "01900000-0000-7000-8000-000000000001",
        "claude_code_version": "2.1.227",
        "model": "claude-sonnet-5",
        "capabilities": []
    })
    .to_string();
    let scripted = Arc::new(HoldOpenBackend::new(claude_ready));
    let mut backends = BackendRegistry::new();
    backends.register(scripted.clone()).unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(
            orch_claude::ClaudeDriver::new(orch_claude::ClaudeDriverConfig {
                executable: "claude-mock".into(),
                max_line_bytes: 1_048_576,
                termination_grace: Duration::from_secs(2),
            })
            .unwrap(),
        ))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([fixture.profile.id])
        .allowed_harnesses([HarnessKind::Claude])
        .allowed_approval_decisions([
            ApprovalDecision::AllowOnce,
            ApprovalDecision::AllowSession,
            ApprovalDecision::Deny,
        ])
        .build()
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, dir.path().join("sessions")).unwrap(),
    );

    let controller = ControlLoop::new(
        Arc::new(runner.connector()),
        Arc::clone(&manager),
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: Some(RuntimeBackend::Local),
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: std::collections::BTreeMap::new(),
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: BTreeSet::from([
                    RuntimeCapability::ProcessExecution,
                    RuntimeCapability::HttpPolicy,
                    RuntimeCapability::DnsPolicy,
                ]),
                acp_agents: Vec::new(),
                capacity: 4,
            },
            heartbeat_interval: Duration::from_millis(100),
            reconnect_delay: Duration::from_millis(10),
            max_pending_events: 128,
            max_pending_bytes: 1024 * 1024,
        },
    )
    .unwrap()
    .with_spool(
        dir.path().join("spool"),
        SpoolIdentity {
            orchestrator_id: runner.id.clone(),
            profile_id: fixture.profile.id,
            endpoint: fixture.endpoint.clone(),
        },
    )
    .unwrap()
    .with_network_config(ControlNetworkConfig {
        bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
        prompt_timeout: Duration::from_secs(30),
        is_tls_interception_enabled: false,
        is_service_tunnels_enabled: false,
        upstream_ca_pems: vec![],
        resolver: Arc::new(StaticResolver(vec!["93.184.216.34".parse().unwrap()])),
        dns_servers: vec![],
        is_cluster_dns_allowed: false,
    });

    let (shutdown, receiver) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move { controller.run(receiver).await });
    let _guard = AbortOnDrop(task.abort_handle());
    while fixture.machine(&runner.id).await.connection_id.is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // 4. Admit and start session under the Prompt policy.
    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    start
        .request
        .allowed_actions
        .insert(SessionAction::RespondApproval);
    start.request.options.runtime.network = NetworkAccess::Policy {
        id: "prompt-egress".into(),
        revision: 1,
    };
    let session_id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();

    // Wait for Ready event (confirms session published and mark_network_ready() flipped).
    loop {
        let events = fixture
            .server
            .session_events(&fixture.admin, &session_id.to_string(), 0)
            .await
            .unwrap();
        if events
            .iter()
            .any(|e| matches!(e.event, HarnessEvent::Ready { .. }))
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Send a turn so latest_turn is populated and verify turn_id flows to both prompt events.
    let turn_id = TurnId::new();
    fixture
        .server
        .command(
            &fixture.admin,
            CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: fixture.admin.actor_id,
                session_id,
                command: HarnessCommand::SendMessage {
                    turn_id,
                    text: "fetch external endpoints".into(),
                },
            },
        )
        .await
        .unwrap();
    // Wait until the orchestrator acknowledges the SendMessage assignment so latest_turn is set.
    while fixture.machine(&runner.id).await.acknowledged_assignment < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Extract the injected authenticated proxy URL from the spawned session spec.
    let specs = scripted.0.specs().await;
    assert_eq!(specs.len(), 1);
    let proxy_url = specs[0]
        .environment
        .iter()
        .find(|(k, _)| *k == "HTTP_PROXY")
        .expect("HTTP_PROXY must be injected")
        .1
        .expose()
        .to_owned();
    let parsed_proxy = url::Url::parse(&proxy_url).unwrap();
    let proxy_client = reqwest::Client::builder()
        .proxy(
            reqwest::Proxy::all(format!(
                "http://{}:{}",
                parsed_proxy.host_str().unwrap(),
                parsed_proxy.port().unwrap()
            ))
            .unwrap()
            .basic_auth(parsed_proxy.username(), parsed_proxy.password().unwrap()),
        )
        .build()
        .unwrap();

    // 5. Verify allowlisted SSE stream succeeds immediately over the live session proxy.
    let mut sse_resp = proxy_client
        .get(format!("http://127.0.0.1:{sse_port}/events"))
        .send()
        .await
        .unwrap();
    assert_eq!(sse_resp.status(), 200);
    let mut body = Vec::new();
    while let Some(chunk) = sse_resp.chunk().await.unwrap() {
        body.extend_from_slice(&chunk);
    }
    assert_eq!(body, b"data: ok-1\ndata: ok-2\n");
    sse_task.await.unwrap();

    // 6. Trigger TWO concurrent prompts to test multi-prompt waiting_for_approval status retention.
    let req_a = tokio::spawn({
        let client = proxy_client.clone();
        async move {
            client
                .get("http://first.example:80/a")
                .timeout(Duration::from_secs(5))
                .send()
                .await
        }
    });
    let req_b = tokio::spawn({
        let client = proxy_client.clone();
        async move {
            client
                .get("http://second.example:80/b")
                .timeout(Duration::from_secs(5))
                .send()
                .await
        }
    });

    let (id_a, id_b) = loop {
        let events = fixture
            .server
            .session_events(&fixture.admin, &session_id.to_string(), 0)
            .await
            .unwrap();
        let mut found_a = None;
        let mut found_b = None;
        for env in &events {
            if let HarnessEvent::NetworkPromptRequested {
                request_id,
                turn_id: seen_turn,
                host,
                ..
            } = &env.event
            {
                assert_eq!(*seen_turn, Some(turn_id));
                if host == "first.example" {
                    found_a = Some(*request_id);
                } else if host == "second.example" {
                    found_b = Some(*request_id);
                }
            }
        }
        if let (Some(a), Some(b)) = (found_a, found_b) {
            break (a, b);
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    };

    assert_eq!(
        fixture
            .server
            .session(&fixture.admin, &session_id.to_string())
            .await
            .unwrap()
            .value
            .status,
        "waiting_for_approval"
    );

    // 7. Unauthorized actor is rejected on RespondNetworkPrompt.
    let outsider = Principal {
        actor_id: ActorId::new(),
        is_admin: false,
        profiles: BTreeSet::new(),
        targets: BTreeSet::new(),
    };
    assert!(matches!(
        fixture
            .server
            .command(
                &outsider,
                CommandEnvelope {
                    command_id: CommandId::new(),
                    actor_id: outsider.actor_id,
                    session_id,
                    command: HarnessCommand::RespondNetworkPrompt {
                        request_id: id_a,
                        decision: ApprovalDecision::AllowSession,
                    },
                },
            )
            .await,
        Err(ServerError::Forbidden)
    ));

    // 8. Resolve FIRST prompt (AllowSession): status MUST remain waiting_for_approval because second is pending!
    fixture
        .server
        .command(
            &fixture.admin,
            CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: fixture.admin.actor_id,
                session_id,
                command: HarnessCommand::RespondNetworkPrompt {
                    request_id: id_a,
                    decision: ApprovalDecision::AllowSession,
                },
            },
        )
        .await
        .unwrap();

    loop {
        let events = fixture
            .server
            .session_events(&fixture.admin, &session_id.to_string(), 0)
            .await
            .unwrap();
        if events.iter().any(|e| {
            matches!(
                e.event,
                HarnessEvent::NetworkPromptResolved {
                    request_id,
                    turn_id: seen_turn,
                    decision: NetworkPromptOutcome::AllowSession,
                    ..
                } if request_id == id_a && seen_turn == Some(turn_id)
            )
        }) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    assert_eq!(
        fixture
            .server
            .session(&fixture.admin, &session_id.to_string())
            .await
            .unwrap()
            .value
            .status,
        "waiting_for_approval"
    );

    // 9. Resolve SECOND prompt (Deny): now status returns to "running" and req_b gets 403!
    fixture
        .server
        .command(
            &fixture.admin,
            CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: fixture.admin.actor_id,
                session_id,
                command: HarnessCommand::RespondNetworkPrompt {
                    request_id: id_b,
                    decision: ApprovalDecision::Deny,
                },
            },
        )
        .await
        .unwrap();

    loop {
        let status = fixture
            .server
            .session(&fixture.admin, &session_id.to_string())
            .await
            .unwrap()
            .value
            .status;
        if status == "ready" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    let resp_b = req_b.await.unwrap().unwrap();
    assert_eq!(resp_b.status(), 403);
    // Abort req_a if it's still attempting TCP connect to 93.184.216.34:80 (offline sandbox).
    req_a.abort();

    // 10. Profile without RespondApproval permission rejects RespondNetworkPrompt.
    let current_rev = fixture
        .server
        .store
        .get("profiles", &fixture.profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    let mut no_approval = fixture.profile.clone();
    no_approval
        .allowed_actions
        .remove(&SessionAction::RespondApproval);
    fixture
        .server
        .put_profile(&fixture.admin, Some(current_rev), no_approval)
        .await
        .unwrap();
    assert!(matches!(
        fixture
            .server
            .command(
                &fixture.admin,
                CommandEnvelope {
                    command_id: CommandId::new(),
                    actor_id: fixture.admin.actor_id,
                    session_id,
                    command: HarnessCommand::RespondNetworkPrompt {
                        request_id: RequestId::new(),
                        decision: ApprovalDecision::Deny,
                    },
                },
            )
            .await,
        Err(ServerError::Forbidden)
    ));

    let _ = shutdown.send(true);
    let _ = task.await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn workspace_placement_and_git_redemption_enforce_network_policy_capabilities() {
    use gatehouse_workspace::{AcquisitionRoute, PlacementPolicy, WorkspaceSource};
    use mochiba_sessions::SessionWorkspace as _;
    use mochiba_state::Machine;
    use mochiba_workspaces::{
        WorkspaceBindings as _, WorkspaceCredentials as _, WorkspaceService as _,
    };

    let (dir, server, actor, _) = mochiba_testkit::fixture().await;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let vault = gatehouse_vault::Vault::open(server.store.clone(), &dir.path().join("key"))
        .await
        .unwrap();
    let server = server.with_vault(Arc::new(vault));
    let mut profile = mochiba_testkit::profile();

    // 1. Create an enabled DefaultDeny policy and bind the profile to it.
    server
        .put_network_policy(
            &actor,
            None,
            NetworkPolicyDefinition {
                id: "git-egress".into(),
                label: "Git egress".into(),
                enabled: true,
                mode: NetworkPolicyMode::DefaultDeny,
                allow: vec![NetworkRule {
                    destination: DestinationPattern::Host {
                        name: "git.example.invalid".into(),
                    },
                    protocol: ServiceProtocol::Https,
                    ports: vec![443],
                }],
                deny: vec![],
                tls: TlsInspection::Passthrough,
                rules: vec![],
                placement: gatehouse_wire::EgressPlacement::Auto,
                socks5_enabled: false,
                websocket_enabled: false,
                upstream_proxy: None,
                audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                upstream_ca_pems: vec![],
            },
        )
        .await
        .unwrap();
    profile.runtime.network = NetworkAccess::Policy {
        id: "git-egress".into(),
        revision: 1,
    };
    server
        .put_profile(&actor, None, profile.clone())
        .await
        .unwrap();

    // 2. Store a vault git credential for the workspace.
    let repository = "https://git.example.invalid/project.git";
    server
        .vault()
        .unwrap()
        .put(
            gatehouse_vault::Access {
                actor_id: actor.actor_id,
                is_admin: actor.is_admin,
            },
            gatehouse_vault::CredentialMetadata {
                id: "policy-git-key".into(),
                label: "Policy git key".into(),
                owner: CredentialOwner::User(actor.actor_id),
                is_active: true,
                ai: None,
                git: Some(GitCredentialBinding {
                    repository: repository.into(),
                    kind: GitCredentialKind::HttpsToken,
                }),
                allowed_profiles: vec![profile.id],
                allowed_harnesses: vec![],
                allowed_environment_names: vec!["GIT_AUTH".into()],
                allowed_deliveries: vec![gatehouse_vault::Delivery {
                    purpose: CredentialPurpose::AssetFetch,
                    recipient: git_credential_recipient(repository).unwrap(),
                }],
            },
            orch_runtime::SecretString::new(
                r#"{"kind":"https_token","username":"fixture","token":"policy-git-token"}"#,
            ),
            None,
        )
        .await
        .unwrap();

    // 3. Register two online machines: "a-incapable" (missing HttpPolicy/DnsPolicy) and "b-capable".
    let now = mochiba_state::now();
    let mk_machine = |id: &str, caps: BTreeSet<RuntimeCapability>| Machine {
        id: id.into(),
        profile_id: profile.id,
        deployment_id: None,
        fingerprint: format!("fp-{id}"),
        expires_at: now + 3600,
        is_revoked: false,
        is_draining: false,
        runtime_epoch: Some(RequestId::new()),
        connection_id: Some(RequestId::new()),
        last_heartbeat: now,
        runtime_backend: Some(RuntimeBackend::Local),
        runtime_report: None,
        workspace_git_origins: vec!["https://git.example.invalid".into()],
        is_workspace_git_credentials_available: true,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_roots: std::collections::BTreeMap::new(),
        capacity: 4,
        capabilities: caps,
        acp_agents: Vec::new(),
        next_assignment: 0,
        acknowledged_assignment: 0,
        received_events: 0,
    };
    let incapable = mk_machine(
        "a-incapable",
        BTreeSet::from([RuntimeCapability::ProcessExecution]),
    );
    let mut capable = mk_machine(
        "b-capable",
        BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::HttpPolicy,
            RuntimeCapability::DnsPolicy,
        ]),
    );
    for m in [&incapable, &capable] {
        server.save("machines", &m.id, None, m).await.unwrap();
        server
            .connections
            .lock()
            .await
            .insert(m.id.clone(), m.connection_id.unwrap());
    }

    // 4. Create an Eligible workspace (no explicit machine_id) and start a session.
    let mut workspace = crate::workspaces::definition(actor.actor_id, profile.id);
    workspace.id = "policy-git-ws".into();
    workspace.label = "Policy git workspace".into();
    workspace.source = WorkspaceSource::Git {
        repository: repository.into(),
        reference: "main".into(),
        credential_id: Some("policy-git-key".into()),
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    workspace.placement = PlacementPolicy::Eligible {
        machine_ids: BTreeSet::new(),
    };
    server.put_workspace(&actor, None, workspace).await.unwrap();

    let mut launch = crate::workspaces::launch::request(&actor, &profile);
    launch.envelope.request.options.runtime = profile.runtime.clone();
    let session_id = launch.envelope.request.session_id;
    server
        .start_workspace(&actor, "policy-git-ws", launch)
        .await
        .unwrap();
    // Placement must skip a-incapable and choose b-capable!
    let started = server
        .session(&actor, &session_id.to_string())
        .await
        .unwrap();
    assert_eq!(started.value.machine_id, "b-capable");

    // 5. redeem_workspace_git succeeds on capable orchestrator with NetworkAccess::Policy!
    let binding = server
        .workspace_session_binding(session_id)
        .await
        .unwrap()
        .unwrap();
    let secret = server
        .redeem_workspace_git("b-capable", capable.connection_id.unwrap(), &binding)
        .await
        .unwrap();
    assert!(secret.expose_secret().contains("policy-git-token"));

    // 6. Removing HttpPolicy from b-capable makes redeem_workspace_git fail closed (Unavailable).
    let rev = server
        .store
        .get("machines", "b-capable")
        .await
        .unwrap()
        .unwrap()
        .revision;
    capable.capabilities.remove(&RuntimeCapability::HttpPolicy);
    server
        .save("machines", "b-capable", Some(rev), &capable)
        .await
        .unwrap();
    assert!(matches!(
        server
            .redeem_workspace_git("b-capable", capable.connection_id.unwrap(), &binding)
            .await,
        Err(ServerError::Unavailable)
    ));

    // 7. Restoring HttpPolicy and attaching a tunnel_id still fails closed (ServiceTunnels boundary).
    let rev = server
        .store
        .get("machines", "b-capable")
        .await
        .unwrap()
        .unwrap()
        .revision;
    capable.capabilities.insert(RuntimeCapability::HttpPolicy);
    server
        .save("machines", "b-capable", Some(rev), &capable)
        .await
        .unwrap();
    server
        .put_network_tunnel(
            &actor,
            None,
            TunnelDefinition {
                id: "git-tunnel".into(),
                label: "Git tunnel".into(),
                enabled: true,
                policy_id: "git-egress".into(),
                policy_revision: 1,
                route: TunnelRoute::Orchestrator,
                host: "git.example.invalid".into(),
                port: 443,
                protocol: ServiceProtocol::Https,
                allowed_profiles: BTreeSet::from([profile.id]),
            },
        )
        .await
        .unwrap();
    let prof_rev = server
        .store
        .get("profiles", &profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    profile.tunnel_ids.insert("git-tunnel".into());
    server
        .put_profile(&actor, Some(prof_rev), profile)
        .await
        .unwrap();
    assert!(matches!(
        server
            .redeem_workspace_git("b-capable", capable.connection_id.unwrap(), &binding)
            .await,
        Err(ServerError::Unavailable)
    ));

    // 8. Adding ServiceTunnels to b-capable permits redeem_workspace_git for Orchestrator tunnels.
    let rev = server
        .store
        .get("machines", "b-capable")
        .await
        .unwrap()
        .unwrap()
        .revision;
    capable
        .capabilities
        .insert(RuntimeCapability::ServiceTunnels);
    server
        .save("machines", "b-capable", Some(rev), &capable)
        .await
        .unwrap();
    let secret = server
        .redeem_workspace_git("b-capable", capable.connection_id.unwrap(), &binding)
        .await
        .unwrap();
    assert!(secret.expose_secret().contains("policy-git-token"));
}
