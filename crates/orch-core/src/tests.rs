use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;

use async_trait::async_trait;
use gatehouse_wire::{
    ActorId, ApprovalDecision, ApprovalPolicy, CommandEnvelope, CommandId, ExecutionTarget,
    HarnessCommand, HarnessKind, HarnessOptions, ProfileId, RequestId, SessionAction, SessionId,
    SessionIdentity, StartSessionEnvelope, StartSessionRequest, TurnId,
};
use orch_driver::{
    DriverError, DriverLaunchContext, DriverRegistry, HarnessDriver, HarnessSession, ProbeReport,
    ProbeRequest,
};
use orch_runtime::{BackendKind, ExecutionBackend};
use orch_testkit::{ProcessScript, ScriptedBackend, StubDriver, StubSession};
use tokio::sync::{Mutex, Semaphore};

use crate::paths::SessionPaths;
use crate::{BackendRegistry, CoreError, PolicyBuilder, SessionManager};

struct Fixture {
    temporary: tempfile::TempDir,
    actor_id: ActorId,
    profile_id: ProfileId,
    driver: Arc<StubDriver>,
    manager: SessionManager,
}

impl Fixture {
    fn new(max_sessions: usize) -> Self {
        let temporary = tempfile::TempDir::new().unwrap();
        let workspace = temporary.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        let profile_id = ProfileId::new();
        let policy = PolicyBuilder::new([workspace])
            .unwrap()
            .allowed_profiles([profile_id])
            .allowed_actions([
                SessionAction::Start,
                SessionAction::SendInput,
                SessionAction::Observe,
                SessionAction::RespondApproval,
                SessionAction::Interrupt,
                SessionAction::Terminate,
                SessionAction::BrowseFiles,
                SessionAction::CreateFiles,
            ])
            .max_sessions(max_sessions)
            .build()
            .unwrap();
        let driver = Arc::new(StubDriver::new(HarnessKind::Codex));
        let mut drivers = DriverRegistry::new();
        drivers.register(driver.clone()).unwrap();
        let backend = Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::default()],
        ));
        let mut backends = BackendRegistry::new();
        backends.register(backend).unwrap();
        let manager =
            SessionManager::new(policy, drivers, backends, temporary.path().join("sessions"))
                .unwrap();
        Self {
            temporary,
            actor_id: ActorId::new(),
            profile_id,
            driver,
            manager,
        }
    }

    fn start(&self) -> StartSessionEnvelope {
        let workspace = self.temporary.path().join("workspace");
        StartSessionEnvelope {
            actor_id: self.actor_id,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: SessionId::new(),
                owner_id: self.actor_id,
                profile_id: self.profile_id,
                harness: HarnessKind::Codex,
                workspace: workspace.to_string_lossy().into_owned(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options: HarnessOptions::default(),
                assets: Vec::new(),
                allowed_actions: BTreeSet::from([
                    SessionAction::Start,
                    SessionAction::SendInput,
                    SessionAction::Observe,
                    SessionAction::RespondApproval,
                    SessionAction::Terminate,
                ]),
            },
        }
    }
}

#[tokio::test]
async fn standalone_lifecycle_is_exercised_without_a_real_harness() {
    let fixture = Fixture::new(2);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    let event = fixture
        .manager
        .next_event(fixture.actor_id, session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(event.sequence, 1);

    let send = CommandEnvelope {
        command_id: CommandId::new(),
        session_id,
        actor_id: fixture.actor_id,
        command: HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "hello".to_owned(),
        },
    };
    fixture.manager.send_command(send).await.unwrap();
    assert_eq!(
        fixture
            .driver
            .last_session()
            .await
            .unwrap()
            .commands()
            .await
            .len(),
        1
    );

    fixture
        .manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id,
            actor_id: fixture.actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    assert_eq!(fixture.manager.session_count().await, 0);
}

#[tokio::test]
async fn start_is_idempotent_and_capacity_is_atomic() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let first = fixture.manager.start(start.clone()).await.unwrap();
    let replay = fixture.manager.start(start).await.unwrap();
    assert!(!first.is_replayed);
    assert!(replay.is_replayed);
    assert!(matches!(
        fixture.manager.start(fixture.start()).await,
        Err(CoreError::CapacityExhausted)
    ));
}

#[tokio::test]
async fn start_replay_requires_the_exact_authorized_envelope() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    fixture.manager.start(start.clone()).await.unwrap();

    let actor_id = ActorId::new();
    let mut reused = start;
    reused.actor_id = actor_id;
    reused.request.owner_id = actor_id;
    assert!(matches!(
        fixture.manager.start(reused).await,
        Err(CoreError::Conflict("idempotency key was reused"))
    ));
    assert_eq!(fixture.driver.launches().await.len(), 1);
}

#[tokio::test]
async fn command_replay_requires_the_exact_authorized_payload() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    let command_id = CommandId::new();
    let turn_id = TurnId::new();
    let command = CommandEnvelope {
        command_id,
        session_id,
        actor_id: fixture.actor_id,
        command: HarnessCommand::SendMessage {
            turn_id,
            text: "first".to_owned(),
        },
    };

    assert!(
        !fixture
            .manager
            .send_command(command.clone())
            .await
            .unwrap()
            .is_replayed
    );
    assert!(
        fixture
            .manager
            .send_command(command.clone())
            .await
            .unwrap()
            .is_replayed
    );
    let mut reused = command;
    reused.command = HarnessCommand::SendMessage {
        turn_id,
        text: "different".to_owned(),
    };
    assert!(matches!(
        fixture.manager.send_command(reused).await,
        Err(CoreError::Conflict("command ID was reused"))
    ));
    assert_eq!(
        fixture
            .driver
            .last_session()
            .await
            .unwrap()
            .commands()
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn completed_session_identifier_cannot_be_reused() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start.clone()).await.unwrap();
    fixture
        .manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id,
            actor_id: fixture.actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    let mut reused = start;
    reused.idempotency_key = CommandId::new();

    assert!(matches!(
        fixture.manager.start(reused).await,
        Err(CoreError::Conflict("session ID already exists"))
    ));
    assert_eq!(fixture.driver.launches().await.len(), 1);
}

#[tokio::test]
async fn actor_cannot_observe_or_control_another_session() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    assert!(matches!(
        fixture.manager.next_event(ActorId::new(), session_id).await,
        Err(CoreError::SessionUnavailable)
    ));
}

#[tokio::test]
async fn workspace_outside_profile_is_denied_before_driver_launch() {
    let fixture = Fixture::new(1);
    let mut start = fixture.start();
    start.request.workspace = fixture.temporary.path().to_string_lossy().into_owned();
    assert!(matches!(
        fixture.manager.start(start).await,
        Err(CoreError::Unauthorized(_))
    ));
    let launches = fixture.driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}

#[tokio::test]
async fn unassigned_profile_is_denied_before_driver_launch() {
    let fixture = Fixture::new(1);
    let mut start = fixture.start();
    start.request.profile_id = ProfileId::new();
    assert!(matches!(
        fixture.manager.start(start).await,
        Err(CoreError::Unauthorized(_))
    ));
    let launches = fixture.driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}

#[tokio::test]
async fn approval_policy_cannot_exceed_the_profile() {
    let fixture = Fixture::new(1);
    let mut start = fixture.start();
    start.request.options.approval_policy = ApprovalPolicy::Never;
    assert!(matches!(
        fixture.manager.start(start).await,
        Err(CoreError::Unauthorized(_))
    ));
    let launches = fixture.driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}

#[tokio::test]
async fn session_wide_approval_cannot_exceed_the_profile() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    let command = CommandEnvelope {
        command_id: CommandId::new(),
        session_id,
        actor_id: fixture.actor_id,
        command: HarnessCommand::RespondApproval {
            request_id: RequestId::new(),
            decision: ApprovalDecision::AllowSession,
        },
    };

    assert!(matches!(
        fixture.manager.send_command(command).await,
        Err(CoreError::Unauthorized(_))
    ));
    let commands = fixture
        .driver
        .last_session()
        .await
        .unwrap()
        .commands()
        .await;
    assert!(commands.is_empty(), "not empty: {commands:?}");
}

#[tokio::test]
async fn additional_directories_are_canonicalized_and_authorized() {
    let fixture = Fixture::new(1);
    let allowed = fixture.temporary.path().join("workspace/allowed");
    fs::create_dir(&allowed).unwrap();
    let mut start = fixture.start();
    start
        .request
        .options
        .additional_directories
        .push("allowed".to_owned());
    fixture.manager.start(start).await.unwrap();
    let launches = fixture.driver.launches().await;
    assert_eq!(
        launches[0].options.additional_directories,
        vec![allowed.to_string_lossy().into_owned()]
    );
}

#[tokio::test]
async fn additional_directory_outside_profile_is_denied() {
    let fixture = Fixture::new(1);
    let outside = fixture.temporary.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let mut start = fixture.start();
    start
        .request
        .options
        .additional_directories
        .push(outside.to_string_lossy().into_owned());
    assert!(matches!(
        fixture.manager.start(start).await,
        Err(CoreError::Unauthorized(_))
    ));
    let launches = fixture.driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}

#[tokio::test]
async fn local_identity_requires_every_group_to_be_authorized() {
    let temporary = tempfile::TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_local_uids([1_001])
        .allowed_local_gids([1_001])
        .build()
        .unwrap();
    let driver = Arc::new(StubDriver::new(HarnessKind::Codex));
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::default()],
        )))
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap();
    let actor_id = ActorId::new();
    let start = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Unix {
                    uid: 1_001,
                    gid: 1_001,
                    supplementary_groups: vec![1_002],
                },
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: BTreeSet::from([SessionAction::Start]),
        },
    };

    assert!(matches!(
        manager.start(start).await,
        Err(CoreError::Unauthorized(_))
    ));
    let launches = driver.launches().await;
    assert!(launches.is_empty(), "not empty: {launches:?}");
}

#[tokio::test]
async fn shutdown_waits_for_a_concurrent_start_and_cleans_it_up() {
    let temporary = tempfile::TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let actor_id = ActorId::new();
    let profile_id = ProfileId::new();
    let driver = Arc::new(BlockingDriver::default());
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::default()],
        )))
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap(),
    );
    let envelope = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: BTreeSet::from([SessionAction::Start]),
        },
    };
    let start = tokio::spawn({
        let manager = manager.clone();
        async move { manager.start(envelope).await }
    });
    driver.wait_until_started().await;
    let stop = tokio::spawn({
        let manager = manager.clone();
        async move { manager.ensure_stopped().await }
    });
    while !manager.is_stopping().await {
        tokio::task::yield_now().await;
    }
    driver.release();

    assert!(matches!(
        start.await.unwrap(),
        Err(CoreError::Conflict("orchestrator is stopping"))
    ));
    stop.await.unwrap().unwrap();
    assert_eq!(manager.session_count().await, 0);
    assert!(driver.session().await.unwrap().is_terminated());
}

struct BlockingDriver {
    started: Semaphore,
    release: Semaphore,
    session: Mutex<Option<Arc<StubSession>>>,
}

impl Default for BlockingDriver {
    fn default() -> Self {
        Self {
            started: Semaphore::new(0),
            release: Semaphore::new(0),
            session: Mutex::new(None),
        }
    }
}

impl BlockingDriver {
    async fn wait_until_started(&self) {
        self.started.acquire().await.unwrap().forget();
    }

    fn release(&self) {
        self.release.add_permits(1);
    }

    async fn session(&self) -> Option<Arc<StubSession>> {
        self.session.lock().await.clone()
    }
}

#[async_trait]
impl HarnessDriver for BlockingDriver {
    fn kind(&self) -> HarnessKind {
        HarnessKind::Codex
    }

    async fn probe(
        &self,
        _backend: Arc<dyn ExecutionBackend>,
        _request: ProbeRequest,
    ) -> Result<ProbeReport, DriverError> {
        Err(DriverError::Unsupported {
            harness: HarnessKind::Codex,
            operation: "blocking test probe",
        })
    }

    async fn launch(
        &self,
        _backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        context.ensure_valid()?;
        self.started.add_permits(1);
        self.release
            .acquire()
            .await
            .map_err(|_| DriverError::Closed(HarnessKind::Codex))?
            .forget();
        let session = Arc::new(StubSession::new(context.session_id, HarnessKind::Codex));
        *self.session.lock().await = Some(session.clone());
        Ok(session)
    }
}

#[cfg(unix)]
#[test]
fn session_cleanup_refuses_a_symlinked_home() {
    use std::os::unix::fs::symlink;

    let temporary = tempfile::TempDir::new().unwrap();
    let outside = temporary.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("keep"), "safe").unwrap();
    let paths = SessionPaths::new(temporary.path().join("sessions")).unwrap();
    let home = paths.home(SessionId::new());
    symlink(&outside, &home).unwrap();

    assert!(matches!(
        paths.cleanup_home(&home),
        Err(CoreError::Unauthorized(_))
    ));
    assert!(outside.join("keep").exists());
}

#[tokio::test]
async fn usage_is_durable_before_emission_and_retained_after_stop() {
    let fixture = Fixture::new(2);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    let session = fixture.driver.last_session().await.unwrap();
    let turn_id = TurnId::new();
    session
        .push_event(gatehouse_wire::HarnessEvent::UsageObserved {
            turn_id,
            observation: gatehouse_wire::UsageObservation {
                source: gatehouse_wire::UsageSource::Codex,
                scope_id: "thread-1".into(),
                epoch: "thread-1".into(),
                mode: gatehouse_wire::CounterMode::Cumulative,
                is_final: false,
                tokens: gatehouse_wire::TokenCounts {
                    input: Some(0),
                    ..Default::default()
                },
            },
        })
        .await;
    fixture
        .manager
        .next_event(fixture.actor_id, session_id)
        .await
        .unwrap();
    let usage = fixture
        .manager
        .next_event(fixture.actor_id, session_id)
        .await
        .unwrap()
        .unwrap();
    fixture.manager.ensure_stopped().await.unwrap();
    let records = fixture
        .manager
        .usage_records(fixture.actor_id, session_id)
        .await
        .unwrap();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].sequence, usage.sequence);
    assert_eq!(records[0].observation.tokens.input, Some(0));
    assert_eq!(records[0].observation.tokens.output, None);
    assert!(
        fixture
            .manager
            .usage_records(ActorId::new(), session_id)
            .await
            .is_err()
    );
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn filesystem_requires_distinct_grants_and_session_ownership() {
    use gatehouse_wire::{FilesystemOperation, FilesystemRequest, FilesystemResponse};
    let fixture = Fixture::new(2);
    let mut start = fixture.start();
    let session_id = start.request.session_id;
    start
        .request
        .allowed_actions
        .insert(SessionAction::BrowseFiles);
    fs::write(fixture.temporary.path().join("workspace/visible"), "hello").unwrap();
    fixture.manager.start(start).await.unwrap();
    let mut request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: "visible".into(),
        operation: FilesystemOperation::Read {
            offset: 0,
            length: 64,
        },
    };
    let FilesystemResponse::Read { bytes, .. } =
        fixture.manager.filesystem(request.clone()).await.unwrap()
    else {
        panic!()
    };
    assert_eq!(bytes, b"hello");
    request.actor_id = ActorId::new();
    assert!(matches!(
        fixture.manager.filesystem(request.clone()).await,
        Err(CoreError::SessionUnavailable)
    ));
    request.actor_id = fixture.actor_id;
    request.path = "new".into();
    request.operation = FilesystemOperation::Create { bytes: vec![1] };
    assert!(matches!(
        fixture.manager.filesystem(request).await,
        Err(CoreError::Unauthorized(_))
    ));
    fixture.manager.ensure_stopped().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn filesystem_rejects_control_storage_overlap_before_launch() {
    let mut fixture = Fixture::new(2);
    let workspace = fixture.temporary.path().join("workspace");
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([fixture.profile_id])
        .allowed_actions([SessionAction::Start, SessionAction::BrowseFiles])
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers.register(fixture.driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::default()],
        )))
        .unwrap();
    fixture.manager =
        SessionManager::new(policy, drivers, backends, workspace.join("state")).unwrap();
    let mut start = fixture.start();
    start.request.allowed_actions = [SessionAction::Start, SessionAction::BrowseFiles]
        .into_iter()
        .collect();
    assert!(matches!(
        fixture.manager.start(start).await,
        Err(CoreError::Unauthorized(_))
    ));
    assert_eq!(fixture.manager.session_count().await, 0);
}

#[tokio::test]
async fn unavailable_runtime_guarantees_fail_before_materialization() {
    let fixture = Fixture::new(2);
    let mut start = fixture.start();
    start
        .request
        .options
        .runtime
        .required
        .insert(gatehouse_wire::RuntimeCapability::TlsInterception);
    let home = fixture
        .temporary
        .path()
        .join("sessions")
        .join(start.request.session_id.to_string());
    assert!(fixture.manager.start(start).await.is_err());
    assert!(!home.exists());
    assert_eq!(fixture.manager.session_count().await, 0);
}

#[tokio::test]
async fn assigned_network_policy_is_never_silently_ignored() {
    let fixture = Fixture::new(2);
    let mut start = fixture.start();
    start.request.options.runtime.network = gatehouse_wire::NetworkAccess::Policy {
        id: "restricted".into(),
        revision: 1,
    };
    assert!(fixture.manager.start(start).await.is_err());
    assert_eq!(fixture.manager.session_count().await, 0);
}

#[tokio::test]
async fn cancelled_start_keeps_launch_owned_until_shutdown() {
    let fixture = Fixture::new(2);
    let driver = Arc::new(BlockingDriver::default());
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let policy = PolicyBuilder::new([fixture.temporary.path().join("workspace")])
        .unwrap()
        .allowed_profiles([fixture.profile_id])
        .build()
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager = SessionManager::new(
        policy,
        drivers,
        backends,
        fixture.temporary.path().join("cancelled-sessions"),
    )
    .unwrap();
    let start = fixture.start();
    let worker = tokio::spawn({
        let manager = manager.clone();
        async move { manager.start(start).await }
    });
    driver.wait_until_started().await;
    worker.abort();
    assert!(worker.await.unwrap_err().is_cancelled());
    let stop = tokio::spawn({
        let manager = manager.clone();
        async move { manager.ensure_stopped().await }
    });
    while !manager.is_stopping().await {
        tokio::task::yield_now().await;
    }
    driver.release();
    tokio::time::timeout(std::time::Duration::from_secs(2), stop)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(manager.session_count().await, 0);
    assert!(driver.session().await.unwrap().is_terminated());
}

#[tokio::test]
async fn preexisting_home_is_rejected_without_removing_its_contents() {
    let fixture = Fixture::new(2);
    let start = fixture.start();
    let home = fixture
        .temporary
        .path()
        .join("sessions")
        .join(start.request.session_id.to_string());
    fs::create_dir(&home).unwrap();
    fs::write(home.join("existing"), "retained").unwrap();
    assert!(matches!(
        fixture.manager.start(start).await,
        Err(CoreError::Conflict(_))
    ));
    assert_eq!(
        fs::read_to_string(home.join("existing")).unwrap(),
        "retained"
    );
    assert_eq!(fixture.manager.session_count().await, 0);
}

#[tokio::test]
async fn optional_proxy_is_session_bound_materializes_public_trust_and_replays() {
    let fixture = Fixture::new(2);
    let envelope = fixture.start();
    let session_id = envelope.request.session_id;
    let controller = ActorId::new();
    let ca = Arc::new(orch_network::CertificateAuthority::generate().unwrap());
    let policy = orch_network::PolicyEvaluator::new(gatehouse_wire::NetworkPolicy {
        id: "proxy".into(),
        revision: 1,
        mode: gatehouse_wire::NetworkPolicyMode::DefaultDeny,
        tls: gatehouse_wire::TlsInspection::Passthrough,
        allow: vec![],
        deny: vec![],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    })
    .unwrap();
    let gateway = Arc::new(
        orch_network::ServiceGateway::new(
            controller,
            policy,
            Arc::new(orch_network::SystemResolver),
        )
        .unwrap(),
    );
    let grant = gatehouse_wire::ServiceGrant {
        id: "endpoint".into(),
        owner_id: fixture.actor_id,
        session_id,
        policy_id: "proxy".into(),
        policy_revision: 1,
        host: "service.example".into(),
        port: 443,
        protocol: gatehouse_wire::ServiceProtocol::Https,
        route: gatehouse_wire::TunnelRoute::Orchestrator,
        expires_at_unix_ms: u64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_millis(),
        )
        .unwrap()
            + 30_000,
    };
    let services = |grant| crate::SessionServices {
        workspace_artifacts: None,
        workspace_credentials: None,
        session_attachments: None,
        workspace_from: None,
        workspace: None,
        credentials: None,
        remote_assets: None,
        proxy: Some(crate::SessionProxy {
            gateway: gateway.clone(),
            controller,
            grant,
            ca: ca.clone(),
        }),
        network: None,
        agent_tools: None,
        external_mcp: None,
    };
    let mut wrong = grant.clone();
    wrong.session_id = SessionId::new();
    assert!(
        fixture
            .manager
            .start_with_services(envelope.clone(), services(wrong))
            .await
            .is_err()
    );
    assert_eq!(fixture.manager.session_count().await, 0);
    let started = fixture
        .manager
        .start_with_services(envelope.clone(), services(grant.clone()))
        .await
        .unwrap();
    assert!(!started.is_replayed);
    let trust = fixture
        .temporary
        .path()
        .join("sessions")
        .join(session_id.to_string())
        .join("proxy-ca.pem");
    assert_eq!(std::fs::read_to_string(&trust).unwrap(), ca.trust_pem());
    assert!(std::fs::metadata(&trust).unwrap().permissions().readonly());
    assert!(
        fixture
            .manager
            .start_with_services(envelope, services(grant))
            .await
            .unwrap()
            .is_replayed
    );
    fixture.manager.ensure_stopped().await.unwrap();
    assert!(!trust.exists());
}

#[tokio::test]
async fn failed_harness_stream_is_visible_and_rejects_input_but_allows_cleanup() {
    use gatehouse_wire::{HarnessEvent, SessionStatus};

    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    let driver = fixture.driver.last_session().await.unwrap();
    driver
        .push_error(DriverError::protocol(
            HarnessKind::Codex,
            "sensitive provider payload",
        ))
        .await;
    let ready = fixture
        .manager
        .next_event(fixture.actor_id, session_id)
        .await
        .unwrap()
        .unwrap();
    let failed = fixture
        .manager
        .next_event(fixture.actor_id, session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(failed.sequence, ready.sequence + 1);
    assert!(
        matches!(failed.event, HarnessEvent::Error { ref code, ref message, is_retryable: false }
        if code == "harness_stream_failed" && !message.contains("sensitive"))
    );
    assert!(matches!(
        fixture.manager.next_event(ActorId::new(), session_id).await,
        Err(CoreError::SessionUnavailable)
    ));
    let status = fixture
        .manager
        .next_event(fixture.actor_id, session_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(status.sequence, failed.sequence + 1);
    assert!(matches!(
        status.event,
        HarnessEvent::Status {
            status: SessionStatus::Failed
        }
    ));
    assert!(
        fixture
            .manager
            .next_event(fixture.actor_id, session_id)
            .await
            .unwrap()
            .is_none()
    );
    let command = CommandEnvelope {
        actor_id: fixture.actor_id,
        session_id,
        command_id: CommandId::new(),
        command: HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "follow-up".into(),
        },
    };
    assert!(matches!(
        fixture.manager.send_command(command.clone()).await,
        Err(CoreError::SessionUnavailable)
    ));
    let commands = driver.commands().await;
    assert!(commands.is_empty(), "not empty: {commands:?}");
    fixture
        .manager
        .send_command(CommandEnvelope {
            command: HarnessCommand::Terminate,
            ..command
        })
        .await
        .unwrap();
    assert!(driver.is_terminated());
    assert_eq!(fixture.manager.session_count().await, 0);
}

#[tokio::test]
async fn lifecycle_checks_owner_and_failed_suspend_keeps_commands_usable() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    assert!(matches!(
        fixture
            .manager
            .set_session_suspended(ActorId::new(), session, true)
            .await,
        Err(CoreError::SessionUnavailable)
    ));
    assert!(matches!(
        fixture
            .manager
            .set_session_suspended(fixture.actor_id, session, true)
            .await,
        Err(CoreError::Driver(DriverError::Unsupported { .. }))
    ));
    fixture
        .manager
        .send_command(CommandEnvelope {
            actor_id: fixture.actor_id,
            session_id: session,
            command_id: CommandId::new(),
            command: HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: "still usable".into(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        fixture
            .driver
            .last_session()
            .await
            .unwrap()
            .commands()
            .await
            .len(),
        1
    );
    fixture.manager.ensure_stopped().await.unwrap();
}

#[cfg(target_os = "linux")]
#[path = "tests/workspaces.rs"]
mod workspaces;

#[tokio::test]
async fn termination_retries_cleanup_without_a_premature_receipt_or_live_commands() {
    let fixture = Fixture::new(1);
    let start = fixture.start();
    let session_id = start.request.session_id;
    fixture.manager.start(start).await.unwrap();
    let home = fixture
        .temporary
        .path()
        .join("sessions")
        .join(session_id.to_string());
    let saved = fixture.temporary.path().join("saved-session-home");
    fs::rename(&home, &saved).unwrap();
    fs::write(&home, "not a directory").unwrap();
    let terminate = CommandEnvelope {
        command_id: CommandId::new(),
        actor_id: fixture.actor_id,
        session_id,
        command: HarnessCommand::Terminate,
    };
    for _ in 0..2 {
        assert!(
            fixture
                .manager
                .send_command(terminate.clone())
                .await
                .is_err()
        );
        assert_eq!(fixture.manager.session_count().await, 1);
    }
    assert!(matches!(
        fixture
            .manager
            .send_command(CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: fixture.actor_id,
                session_id,
                command: HarnessCommand::SendMessage {
                    turn_id: TurnId::new(),
                    text: "must remain blocked".into()
                },
            })
            .await,
        Err(CoreError::SessionUnavailable)
    ));
    fs::remove_file(&home).unwrap();
    fs::rename(&saved, &home).unwrap();
    let outcome = fixture.manager.send_command(terminate).await.unwrap();
    assert!(!outcome.is_replayed);
    assert_eq!(fixture.manager.session_count().await, 0);
    assert!(!home.exists());
    let driver = fixture.driver.last_session().await.unwrap();
    assert!(driver.is_terminated());
    assert_eq!(driver.commands().await, vec![HarnessCommand::Terminate]);
}

#[tokio::test]
async fn firecracker_policy_enforces_allowed_images_root_identity_and_skips_host_chown() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let allowed_image = format!("registry.example/agent@sha256:{}", "a".repeat(64));
    let other_image = format!("registry.example/agent@sha256:{}", "b".repeat(64));

    let oci_manager = firecracker_test_manager(
        &workspace,
        profile_id,
        Some(&allowed_image),
        dir.path().join("oci-sessions"),
    );
    let make_start = |execution: ExecutionTarget| StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution,
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate]
                .into_iter()
                .collect(),
        },
    };

    for denied in [
        ExecutionTarget::Firecracker {
            image: Some(other_image),
            uid: 10_001,
            gid: 10_001,
        },
        ExecutionTarget::Firecracker {
            image: None,
            uid: 10_001,
            gid: 10_001,
        },
        ExecutionTarget::Firecracker {
            image: Some(allowed_image.clone()),
            uid: 0,
            gid: 10_001,
        },
    ] {
        assert!(matches!(
            oci_manager.start(make_start(denied)).await,
            Err(CoreError::Unauthorized(_))
        ));
    }

    // Allowed image with non-root guest UID 10001 succeeds without host lchown EPERM.
    let started = oci_manager
        .start(make_start(ExecutionTarget::Firecracker {
            image: Some(allowed_image),
            uid: 10_001,
            gid: 10_001,
        }))
        .await
        .unwrap();
    assert_eq!(oci_manager.session_count().await, 1);
    let _ = oci_manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id: started.session_id,
            actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();

    // BYO mode policy (allowed_images empty) accepts image: None.
    let byo_manager = firecracker_test_manager(
        &workspace,
        profile_id,
        None,
        dir.path().join("byo-sessions"),
    );
    let byo_started = byo_manager
        .start(make_start(ExecutionTarget::Firecracker {
            image: None,
            uid: 10_001,
            gid: 10_001,
        }))
        .await
        .unwrap();
    assert_eq!(byo_manager.session_count().await, 1);
    let _ = byo_manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id: byo_started.session_id,
            actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
}

fn firecracker_test_manager(
    workspace: &std::path::Path,
    profile_id: ProfileId,
    allowed_image: Option<&str>,
    sessions_dir: std::path::PathBuf,
) -> SessionManager {
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Firecracker, [])))
        .unwrap();
    let mut builder = PolicyBuilder::new([workspace.to_path_buf()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_backends([BackendKind::Firecracker])
        .root_identity(false);
    if let Some(image) = allowed_image {
        builder = builder.allowed_images([image.to_owned()]);
    }
    SessionManager::new(builder.build().unwrap(), drivers, backends, sessions_dir).unwrap()
}

#[cfg(target_os = "linux")]
#[path = "tests/workspace_git.rs"]
mod workspace_git;

#[cfg(target_os = "linux")]
#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn remote_assets_handle_public_brokerless_continuation_and_kubernetes_denial() {
    use gatehouse_wire::{
        AssetKind, AssetPlacement, CredentialLease, CredentialPurpose, ResolvedAsset,
    };

    struct StaticSource;
    impl orch_assets::AssetSource for StaticSource {
        fn fetch(
            &self,
            asset: &orch_assets::RemoteAsset,
            _: Option<&orch_runtime::SecretString>,
            _: usize,
        ) -> Result<Vec<u8>, orch_assets::AssetFetchError> {
            Ok(asset.locator.as_bytes().to_vec())
        }
    }
    struct SuspendableSession(Arc<dyn orch_driver::HarnessSession>);
    #[async_trait::async_trait]
    impl orch_driver::HarnessSession for SuspendableSession {
        fn harness(&self) -> HarnessKind {
            self.0.harness()
        }
        fn session_id(&self) -> SessionId {
            self.0.session_id()
        }
        async fn send(&self, command: HarnessCommand) -> Result<(), DriverError> {
            self.0.send(command).await
        }
        async fn next_event(&self) -> Result<Option<gatehouse_wire::HarnessEvent>, DriverError> {
            self.0.next_event().await
        }
        async fn suspend(&self) -> Result<(), DriverError> {
            Ok(())
        }
        async fn resume(&self) -> Result<(), DriverError> {
            Ok(())
        }
        async fn ensure_terminated(&self) -> Result<(), DriverError> {
            self.0.ensure_terminated().await
        }
    }
    struct SuspendableDriver(StubDriver);
    #[async_trait::async_trait]
    impl HarnessDriver for SuspendableDriver {
        fn kind(&self) -> HarnessKind {
            self.0.kind()
        }
        async fn probe(
            &self,
            backend: Arc<dyn ExecutionBackend>,
            request: orch_driver::ProbeRequest,
        ) -> Result<orch_driver::ProbeReport, DriverError> {
            self.0.probe(backend, request).await
        }
        async fn launch(
            &self,
            backend: Arc<dyn ExecutionBackend>,
            context: orch_driver::DriverLaunchContext,
        ) -> Result<Arc<dyn orch_driver::HarnessSession>, DriverError> {
            Ok(Arc::new(SuspendableSession(
                self.0.launch(backend, context).await?,
            )))
        }
    }

    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let homes = temp.path().join("homes");
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();

    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(SuspendableDriver(StubDriver::new(
            HarnessKind::Claude,
        ))))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Kubernetes, [])))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_backends([BackendKind::Local, BackendKind::Kubernetes])
        .allowed_images([format!(
            "registry.example.test/harness@sha256:{}",
            "a".repeat(64)
        )])
        .root_identity(false)
        .build()
        .unwrap();
    let manager = SessionManager::new(policy, drivers, backends, &homes).unwrap();

    let make_remote = |kind, placement, target: &str, locator: &str, lease| {
        let resolved = ResolvedAsset::new(kind, placement, target, locator.as_bytes().to_vec());
        orch_assets::RemoteAsset {
            kind,
            placement,
            target: target.into(),
            sha256: resolved.sha256,
            source_id: "src".into(),
            revision: "v1".into(),
            locator: locator.into(),
            is_approved: false,
            credential: lease,
        }
    };
    let make_envelope = |session_id, execution| StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: workspace.to_string_lossy().into_owned(),
            execution,
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::Terminate,
            ]
            .into(),
        },
    };
    let make_scope = |session_id| orch_secrets::SessionCredentialScope {
        actor_id,
        session_id,
        orchestrator_id: "orch-1".into(),
        profile_id,
        harness: HarnessKind::Claude,
    };

    // 1. Public remote assets succeed when broker is None.
    let s1 = SessionId::new();
    let env1 = make_envelope(
        s1,
        ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
    );
    manager
        .start_with_services(
            env1,
            crate::SessionServices {
                remote_assets: Some(crate::SessionRemoteAssets {
                    source: Arc::new(StaticSource),
                    broker: None,
                    scope: make_scope(s1),
                    assets: vec![
                        make_remote(
                            AssetKind::Skill,
                            AssetPlacement::Harness,
                            "src/SKILL.md",
                            "SKILL.md",
                            None,
                        ),
                        make_remote(
                            AssetKind::Instruction,
                            AssetPlacement::Workspace,
                            "AGENTS.md",
                            "AGENTS.md",
                            None,
                        ),
                    ],
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(
            homes
                .join(s1.to_string())
                .join(".claude/skills/src/SKILL.md")
        )
        .unwrap(),
        b"SKILL.md"
    );
    assert_eq!(
        std::fs::read(workspace.join("AGENTS.md")).unwrap(),
        b"AGENTS.md"
    );

    // 2. Credentialed remote asset fails closed when broker is None.
    let s2 = SessionId::new();
    let lease = CredentialLease {
        credential_id: "asset-cred".into(),
        version: 1,
        actor_id,
        session_id: s2,
        orchestrator_id: "orch-1".into(),
        profile_id,
        harness: HarnessKind::Claude,
        environment_name: "ASSET_AUTH".into(),
        purpose: CredentialPurpose::AssetFetch,
        recipient: "src".into(),
        expires_at_unix_seconds: u64::MAX,
    };
    let res = manager
        .start_with_services(
            make_envelope(
                s2,
                ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
            ),
            crate::SessionServices {
                remote_assets: Some(crate::SessionRemoteAssets {
                    source: Arc::new(StaticSource),
                    broker: None,
                    scope: make_scope(s2),
                    assets: vec![make_remote(
                        AssetKind::Skill,
                        AssetPlacement::Harness,
                        "src/SKILL.md",
                        "SKILL.md",
                        Some(lease),
                    )],
                }),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(
        res,
        Err(CoreError::AssetFetch(orch_assets::AssetFetchError::Denied))
    ));

    // 3. Continuation session skips workspace remote assets (would collide with AGENTS.md) while materializing home/harness ones.
    manager
        .set_session_suspended(actor_id, s1, true)
        .await
        .unwrap();
    let s3 = SessionId::new();
    manager
        .start_with_services(
            make_envelope(
                s3,
                ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
            ),
            crate::SessionServices {
                workspace_from: Some(s1),
                remote_assets: Some(crate::SessionRemoteAssets {
                    source: Arc::new(StaticSource),
                    broker: None,
                    scope: make_scope(s3),
                    assets: vec![
                        make_remote(
                            AssetKind::Skill,
                            AssetPlacement::Harness,
                            "src/SKILL.md",
                            "SKILL.md",
                            None,
                        ),
                        make_remote(
                            AssetKind::Instruction,
                            AssetPlacement::Workspace,
                            "AGENTS.md",
                            "AGENTS.md",
                            None,
                        ),
                    ],
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(
        std::fs::read(
            homes
                .join(s3.to_string())
                .join(".claude/skills/src/SKILL.md")
        )
        .unwrap(),
        b"SKILL.md"
    );

    // 4. Kubernetes target rejects non-empty remote_assets fail-closed.
    let s4 = SessionId::new();
    let k8s_res = manager
        .start_with_services(
            make_envelope(
                s4,
                ExecutionTarget::Kubernetes {
                    image: format!("registry.example.test/harness@sha256:{}", "a".repeat(64)),
                    uid: 1000,
                    gid: 1000,
                },
            ),
            crate::SessionServices {
                remote_assets: Some(crate::SessionRemoteAssets {
                    source: Arc::new(StaticSource),
                    broker: None,
                    scope: make_scope(s4),
                    assets: vec![make_remote(
                        AssetKind::Skill,
                        AssetPlacement::Harness,
                        "src/SKILL.md",
                        "SKILL.md",
                        None,
                    )],
                }),
                ..Default::default()
            },
        )
        .await;
    assert!(matches!(k8s_res, Err(CoreError::Unauthorized(_))));
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn network_prompt_multiplexing_preserves_in_flight_driver_reads_and_fingerprints() {
    use gatehouse_wire::{
        ApprovalDecision, CommandEnvelope, CommandId, HarnessCommand, HarnessEvent, NetworkAccess,
        NetworkPolicy, NetworkPolicyMode, NetworkPromptOutcome, RequestId, RuntimeCapability,
        ServiceProtocol, SessionNetworkConfig, TlsInspection,
    };
    use orch_driver::{
        DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
    };
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tokio::sync::Notify;

    struct FixedPublicResolver;
    #[async_trait::async_trait]
    impl orch_network::Resolver for FixedPublicResolver {
        async fn resolve(&self, _: &str) -> Result<Vec<IpAddr>, orch_network::NetworkError> {
            Ok(vec!["93.184.216.34".parse().unwrap()])
        }
    }

    // Simulates a non-cancel-safe driver reader: if dropped mid-await, sets dropped_mid_read!
    struct FragileReadSession {
        session_id: SessionId,
        _process: Arc<dyn orch_runtime::RunningProcess>,
        release_read: Arc<Notify>,
        dropped_mid_read: Arc<AtomicBool>,
        emitted: AtomicBool,
    }
    #[async_trait::async_trait]
    impl HarnessSession for FragileReadSession {
        fn harness(&self) -> HarnessKind {
            HarnessKind::Codex
        }
        fn session_id(&self) -> SessionId {
            self.session_id
        }
        async fn send(&self, _: HarnessCommand) -> Result<(), DriverError> {
            Ok(())
        }
        async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
            struct Guard(Arc<AtomicBool>, bool);
            impl Drop for Guard {
                fn drop(&mut self) {
                    if self.1 {
                        self.0.store(true, Ordering::SeqCst);
                    }
                }
            }
            if self.emitted.swap(true, Ordering::SeqCst) {
                return Ok(None);
            }
            let mut guard = Guard(Arc::clone(&self.dropped_mid_read), true);
            self.release_read.notified().await;
            guard.1 = false;
            Ok(Some(HarnessEvent::TextDelta {
                turn_id: TurnId::new(),
                text: "intact-driver-frame".into(),
            }))
        }
        async fn ensure_terminated(&self) -> Result<(), DriverError> {
            self.release_read.notify_waiters();
            Ok(())
        }
    }

    struct FragileDriver {
        release_read: Arc<Notify>,
        dropped_mid_read: Arc<AtomicBool>,
    }
    #[async_trait::async_trait]
    impl HarnessDriver for FragileDriver {
        fn kind(&self) -> HarnessKind {
            HarnessKind::Codex
        }
        async fn probe(
            &self,
            _: Arc<dyn orch_runtime::ExecutionBackend>,
            _: ProbeRequest,
        ) -> Result<ProbeReport, DriverError> {
            Err(DriverError::Unsupported {
                harness: HarnessKind::Codex,
                operation: "probe",
            })
        }
        async fn launch(
            &self,
            backend: Arc<dyn orch_runtime::ExecutionBackend>,
            context: DriverLaunchContext,
        ) -> Result<Arc<dyn HarnessSession>, DriverError> {
            let spec = context.launch_spec(backend.kind(), "/bin/true")?;
            let process = backend.spawn(spec).await?;
            Ok(Arc::new(FragileReadSession {
                session_id: context.session_id,
                _process: process,
                release_read: Arc::clone(&self.release_read),
                dropped_mid_read: Arc::clone(&self.dropped_mid_read),
                emitted: AtomicBool::new(false),
            }))
        }
    }

    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let release_read = Arc::new(Notify::new());
    let dropped_mid_read = Arc::new(AtomicBool::new(false));

    let scripted = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let mut backends = BackendRegistry::new();
    backends.register(scripted.clone()).unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(FragileDriver {
            release_read: Arc::clone(&release_read),
            dropped_mid_read: Arc::clone(&dropped_mid_read),
        }))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_approval_decisions([
            ApprovalDecision::AllowOnce,
            ApprovalDecision::AllowSession,
            ApprovalDecision::Deny,
        ])
        .build()
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap();

    let start = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    required: BTreeSet::from([
                        RuntimeCapability::HttpPolicy,
                        RuntimeCapability::DnsPolicy,
                    ]),
                    network: NetworkAccess::Policy {
                        id: "prompt-egress".into(),
                        revision: 1,
                    },
                },
                ..HarnessOptions::default()
            },
            assets: vec![],
            allowed_actions: BTreeSet::from([
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::SendInput,
                SessionAction::RespondApproval,
                SessionAction::Terminate,
            ]),
        },
    };
    let make_services = |mode| crate::SessionServices {
        network: Some(crate::SessionNetwork {
            config: SessionNetworkConfig {
                policy: NetworkPolicy {
                    id: "prompt-egress".into(),
                    revision: 1,
                    mode,
                    tls: TlsInspection::Passthrough,
                    allow: vec![],
                    deny: vec![],
                    rules: vec![],
                    placement: gatehouse_wire::EgressPlacement::Auto,
                    socks5_enabled: false,
                    websocket_enabled: false,
                    upstream_proxy: None,
                    audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                    upstream_ca_pems: vec![],
                },
                policy_label: Some("Prompt".into()),
                grants: vec![],
                prompt_timeout_seconds: Some(30),
                placement: gatehouse_wire::EgressPlacement::Auto,
                gatehouse_session_ca_pem: None,
                egress_bindings: vec![],
            },
            bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            prompt_timeout: Duration::from_secs(30),
            resolver: Arc::new(FixedPublicResolver),
            upstream_ca_pems: vec![],
            is_tls_interception_enabled: false,
            is_service_tunnels_enabled: false,
            dns_servers: vec![],
            is_cluster_dns_allowed: false,
            egress: None,
        }),
        ..Default::default()
    };

    let started = manager
        .start_with_services(start.clone(), make_services(NetworkPolicyMode::Prompt))
        .await
        .unwrap();
    assert!(!started.is_replayed);

    // 1. Replaying the same idempotency_key with mutated network mode fails with Conflict.
    assert!(matches!(
        manager
            .start_with_services(
                start.clone(),
                make_services(NetworkPolicyMode::DefaultAllow)
            )
            .await,
        Err(CoreError::Conflict("idempotency key was reused"))
    ));

    // 2. Stale/unknown request_id on RespondNetworkPrompt maps to CoreError::Conflict.
    assert!(matches!(
        manager
            .send_command(CommandEnvelope {
                command_id: CommandId::new(),
                session_id: started.session_id,
                actor_id,
                command: HarnessCommand::RespondNetworkPrompt {
                    request_id: RequestId::new(),
                    decision: ApprovalDecision::Deny,
                },
            })
            .await,
        Err(CoreError::Conflict("network prompt is no longer pending"))
    ));

    // 3. Extract injected proxy URL and trigger a network prompt while driver.next_event() is blocked mid-read.
    let specs = scripted.specs().await;
    let proxy_url = specs[0]
        .environment
        .iter()
        .find(|(k, _)| *k == "HTTP_PROXY")
        .unwrap()
        .1
        .expose()
        .to_owned();
    let parsed = url::Url::parse(&proxy_url).unwrap();
    let addr = format!("{}:{}", parsed.host_str().unwrap(), parsed.port().unwrap());
    let cred = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("{}:{}", parsed.username(), parsed.password().unwrap()),
    );
    let proxy_client = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
        s.write_all(
            format!(
                "GET http://prompted.example:80/hello HTTP/1.1\r\nHost: prompted.example:80\r\nProxy-Authorization: Basic {cred}\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
        let mut resp = [0_u8; 256];
        let _ = s.read(&mut resp).await;
    });

    // SessionManager::next_event delivers NetworkPromptRequested without cancelling driver.next_event().
    let prompt_env = tokio::time::timeout(
        Duration::from_secs(3),
        manager.next_event(actor_id, started.session_id),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    let HarnessEvent::NetworkPromptRequested {
        request_id,
        host,
        port,
        protocol,
        ..
    } = prompt_env.event
    else {
        panic!(
            "expected NetworkPromptRequested, got {:?}",
            prompt_env.event
        );
    };
    assert_eq!(host, "prompted.example");
    assert_eq!(port, 80);
    assert_eq!(protocol, ServiceProtocol::Http);
    assert!(
        !dropped_mid_read.load(Ordering::SeqCst),
        "driver.next_event() must not be cancelled when network prompt arrives"
    );

    manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id: started.session_id,
            actor_id,
            command: HarnessCommand::RespondNetworkPrompt {
                request_id,
                decision: ApprovalDecision::Deny,
            },
        })
        .await
        .unwrap();
    let resolved_env = manager
        .next_event(actor_id, started.session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        resolved_env.event,
        HarnessEvent::NetworkPromptResolved {
            decision: NetworkPromptOutcome::Deny,
            ..
        }
    ));
    proxy_client.await.unwrap();

    // Release driver read and verify the intact driver frame is delivered without corruption.
    release_read.notify_one();
    let driver_env = manager
        .next_event(actor_id, started.session_id)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        driver_env.event,
        HarnessEvent::TextDelta { ref text, .. } if text == "intact-driver-frame"
    ));
    assert!(!dropped_mid_read.load(Ordering::SeqCst));
    manager.ensure_stopped().await.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn multiplexed_events_do_not_starve_driver_under_network_prompt_churn() {
    use gatehouse_wire::{
        ApprovalDecision, CommandId, HarnessCommand, HarnessEvent, NetworkAccess, NetworkPolicy,
        NetworkPolicyMode, RuntimeCapability, ServiceProtocol, SessionNetworkConfig, TlsInspection,
    };
    use orch_driver::{
        DriverError, DriverLaunchContext, HarnessDriver, HarnessSession, ProbeReport, ProbeRequest,
    };
    use std::net::{IpAddr, Ipv4Addr};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    struct FixedPublicResolver;
    #[async_trait::async_trait]
    impl orch_network::Resolver for FixedPublicResolver {
        async fn resolve(&self, _: &str) -> Result<Vec<IpAddr>, orch_network::NetworkError> {
            Ok(vec!["93.184.216.34".parse().unwrap()])
        }
    }

    struct BurstDriverSession {
        session_id: SessionId,
        _process: Arc<dyn orch_runtime::RunningProcess>,
        remaining: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl HarnessSession for BurstDriverSession {
        fn harness(&self) -> HarnessKind {
            HarnessKind::Codex
        }
        fn session_id(&self) -> SessionId {
            self.session_id
        }
        async fn send(&self, _: HarnessCommand) -> Result<(), DriverError> {
            Ok(())
        }
        async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
            if self.remaining.fetch_sub(1, Ordering::SeqCst) == 0 {
                return Ok(None);
            }
            Ok(Some(HarnessEvent::TextDelta {
                turn_id: TurnId::new(),
                text: "driver-delta".into(),
            }))
        }
        async fn ensure_terminated(&self) -> Result<(), DriverError> {
            Ok(())
        }
    }

    struct BurstDriver;
    #[async_trait::async_trait]
    impl HarnessDriver for BurstDriver {
        fn kind(&self) -> HarnessKind {
            HarnessKind::Codex
        }
        async fn probe(
            &self,
            _: Arc<dyn orch_runtime::ExecutionBackend>,
            _: ProbeRequest,
        ) -> Result<ProbeReport, DriverError> {
            Err(DriverError::Unsupported {
                harness: HarnessKind::Codex,
                operation: "probe",
            })
        }
        async fn launch(
            &self,
            backend: Arc<dyn orch_runtime::ExecutionBackend>,
            context: DriverLaunchContext,
        ) -> Result<Arc<dyn HarnessSession>, DriverError> {
            let spec = context.launch_spec(backend.kind(), "/bin/true")?;
            let process = backend.spawn(spec).await?;
            Ok(Arc::new(BurstDriverSession {
                session_id: context.session_id,
                _process: process,
                remaining: AtomicUsize::new(5),
            }))
        }
    }

    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();

    let scripted = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let mut backends = BackendRegistry::new();
    backends.register(scripted.clone()).unwrap();
    let mut drivers = DriverRegistry::new();
    drivers.register(Arc::new(BurstDriver)).unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_harnesses([HarnessKind::Codex])
        .allowed_approval_decisions([ApprovalDecision::Deny])
        .build()
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap();

    let mut request = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: BTreeSet::from([
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::RespondApproval,
                SessionAction::Terminate,
            ]),
        },
    };
    request.request.options.runtime.network = NetworkAccess::Policy {
        id: "churn".into(),
        revision: 1,
    };
    request
        .request
        .options
        .runtime
        .required
        .extend([RuntimeCapability::HttpPolicy, RuntimeCapability::DnsPolicy]);
    let network_config = SessionNetworkConfig {
        policy: NetworkPolicy {
            id: "churn".into(),
            revision: 1,
            mode: NetworkPolicyMode::Prompt,
            tls: TlsInspection::Passthrough,
            allow: vec![],
            deny: vec![],
            rules: vec![],
            placement: gatehouse_wire::EgressPlacement::Auto,
            socks5_enabled: false,
            websocket_enabled: false,
            upstream_proxy: None,
            audit_mode: gatehouse_wire::EgressAuditMode::Standard,
            upstream_ca_pems: vec![],
        },
        policy_label: None,
        grants: vec![],
        prompt_timeout_seconds: Some(5),
        placement: gatehouse_wire::EgressPlacement::Auto,
        gatehouse_session_ca_pem: None,
        egress_bindings: vec![],
    };
    let started = manager
        .start_with_services(
            request,
            crate::SessionServices {
                network: Some(crate::SessionNetwork {
                    config: network_config,
                    bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    prompt_timeout: Duration::from_secs(5),
                    resolver: Arc::new(FixedPublicResolver),
                    upstream_ca_pems: vec![],
                    is_tls_interception_enabled: false,
                    is_service_tunnels_enabled: false,
                    dns_servers: vec![],
                    is_cluster_dns_allowed: false,
                    egress: None,
                }),
                ..crate::SessionServices::default()
            },
        )
        .await
        .unwrap();

    let specs = scripted.specs().await;
    let proxy_url = specs[0]
        .environment
        .iter()
        .find(|(k, _)| *k == "HTTP_PROXY")
        .unwrap()
        .1
        .expose()
        .to_owned();
    let parsed = url::Url::parse(&proxy_url).unwrap();
    let addr = format!("{}:{}", parsed.host_str().unwrap(), parsed.port().unwrap());
    let auth = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        format!("{}:{}", parsed.username(), parsed.password().unwrap()),
    );

    // Pre-fill network_events with prompt churn before reading from manager.next_event.
    for i in 0..10 {
        let mut s = tokio::net::TcpStream::connect(&addr).await.unwrap();
        let req = format!(
            "GET http://churn-{i}.example:80/ HTTP/1.1\r\nHost: churn-{i}.example\r\nProxy-Authorization: Basic {auth}\r\n\r\n"
        );
        tokio::io::AsyncWriteExt::write_all(&mut s, req.as_bytes())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(5)).await;
        drop(s);
    }
    tokio::time::sleep(Duration::from_millis(30)).await;

    // Driver events must still be delivered alongside buffered network events (no starvation).
    let mut saw_driver = false;
    for _ in 0..25 {
        let Some(env) = manager
            .next_event(actor_id, started.session_id)
            .await
            .unwrap()
        else {
            break;
        };
        if matches!(env.event, HarnessEvent::TextDelta { .. }) {
            saw_driver = true;
            break;
        }
    }
    assert!(
        saw_driver,
        "driver events must make forward progress even when network_events is saturated"
    );
    let _ = ServiceProtocol::Http;
    manager.ensure_stopped().await.unwrap();
}

struct DummyMcpUpstream;

#[async_trait::async_trait]
impl orch_mcp::AgentToolUpstream for DummyMcpUpstream {
    async fn list_tools(&self) -> Result<Vec<gatehouse_wire::AgentToolKind>, orch_mcp::McpError> {
        Ok(vec![gatehouse_wire::AgentToolKind::ListSessions])
    }
    async fn call_tool(
        &self,
        _tool: gatehouse_wire::AgentToolKind,
        _arguments: serde_json::Value,
    ) -> Result<gatehouse_wire::AgentToolRpcResponse, orch_mcp::McpError> {
        Ok(gatehouse_wire::AgentToolRpcResponse::CallResult {
            is_error: false,
            content: serde_json::json!({}),
        })
    }
}

fn short_tempdir() -> tempfile::TempDir {
    // Keep Unix socket paths under Linux's 108-byte SUN_LEN when CI sets a long TMPDIR.
    if std::env::temp_dir().as_os_str().len() > 24
        && let Ok(dir) = tempfile::Builder::new().prefix("m-").tempdir_in("/tmp")
    {
        return dir;
    }
    tempfile::Builder::new().prefix("m-").tempdir().unwrap()
}

#[tokio::test]
async fn mcp_bridge_docker_uds_mounts_after_home_identity_and_cleans_up() {
    let dir = short_tempdir();
    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let image = format!("registry.example/agent@sha256:{}", "a".repeat(64));
    let driver = Arc::new(StubDriver::new(HarnessKind::Codex));
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Docker, [])))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_backends([BackendKind::Docker])
        .allowed_images([image.clone()])
        .build()
        .unwrap();
    let sessions_dir = dir.path().join("sessions");
    let manager = SessionManager::new(policy, drivers, backends, sessions_dir.clone()).unwrap();

    #[cfg(unix)]
    let (uid, gid) = (
        nix::unistd::geteuid().as_raw(),
        nix::unistd::getegid().as_raw(),
    );
    #[cfg(not(unix))]
    let (uid, gid) = (1000, 1000);

    let session_id = SessionId::new();
    let envelope = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Docker { image, uid, gid },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    network: gatehouse_wire::NetworkAccess::Disabled,
                    ..Default::default()
                },
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate]
                .into_iter()
                .collect(),
        },
    };
    let services = crate::SessionServices {
        agent_tools: Some(
            crate::AgentToolsSessionService {
                upstream: Arc::new(DummyMcpUpstream),
                direct_token: None,
                direct_expires_at: None,
                direct_endpoint: None,
                direct_ca_file: None,
                bridge_executable: "gatehouse".into(),
            }
            .into(),
        ),
        ..Default::default()
    };
    manager
        .start_with_services(envelope, services)
        .await
        .unwrap();
    let sock = sessions_dir
        .join(session_id.to_string())
        .join(".mcp/bridge.sock");
    assert!(
        sock.exists(),
        "Docker UDS bridge socket must exist while running"
    );
    let launch_ctx = driver.launches().await.pop().unwrap();
    let bridge = launch_ctx.mcp_bridge.expect("mcp_bridge must be injected");
    assert!(bridge
        .env_vars
        .iter()
        .any(|(k, v)| k == "MOCHIBA_MCP_SOCKET" && v.expose() == "/home/agent/.mcp/bridge.sock"));

    manager.ensure_stopped().await.unwrap();
    assert!(!sock.exists(), "UDS socket must be removed on session stop");
}

#[tokio::test]
async fn mcp_bridge_fails_closed_when_vm_runtime_has_network_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let manager = firecracker_test_manager(&workspace, profile_id, None, dir.path().join("fc"));
    let envelope = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Firecracker {
                image: None,
                uid: 10_001,
                gid: 10_001,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    network: gatehouse_wire::NetworkAccess::Disabled,
                    ..Default::default()
                },
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate]
                .into_iter()
                .collect(),
        },
    };
    let services = crate::SessionServices {
        agent_tools: Some(
            crate::AgentToolsSessionService {
                upstream: Arc::new(DummyMcpUpstream),
                direct_token: Some(orch_runtime::SecretString::new("a".repeat(64))),
                direct_expires_at: Some(4_102_444_800),
                direct_endpoint: Some(url::Url::parse("https://gatehouse.invalid").unwrap()),
                direct_ca_file: None,
                bridge_executable: "gatehouse".into(),
            }
            .into(),
        ),
        ..Default::default()
    };
    assert!(matches!(
        manager.start_with_services(envelope, services).await,
        Err(CoreError::Unauthorized(_))
    ));
}

#[tokio::test]
async fn mcp_bridge_firecracker_delivers_base64_ca_pem_and_token_expiry() {
    use base64::Engine as _;

    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let home = dir.path().join("home");
    fs::create_dir(&workspace).unwrap();
    fs::create_dir(&home).unwrap();
    let ca_file = dir.path().join("ca.pem");
    let ca_pem = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n";
    fs::write(&ca_file, ca_pem).unwrap();

    let envelope = StartSessionEnvelope {
        actor_id: ActorId::new(),
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: ActorId::new(),
            profile_id: ProfileId::new(),
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Firecracker {
                image: None,
                uid: 10_001,
                gid: 10_001,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    network: gatehouse_wire::NetworkAccess::Unrestricted,
                    ..Default::default()
                },
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate]
                .into_iter()
                .collect(),
        },
    };
    let service = crate::AgentToolsSessionService {
        upstream: Arc::new(DummyMcpUpstream),
        direct_token: Some(orch_runtime::SecretString::new("a".repeat(64))),
        direct_expires_at: Some(4_102_444_800),
        direct_endpoint: Some(url::Url::parse("https://gatehouse.invalid").unwrap()),
        direct_ca_file: Some(ca_file),
        bridge_executable: "gatehouse".into(),
    };
    let prepared = crate::manager::mcp_bridge::prepare_mcp_bridge(
        service,
        &envelope,
        &home,
        orch_runtime::BackendKind::Firecracker,
    )
    .await
    .expect("firecracker direct bridge");
    let env_map: std::collections::BTreeMap<&str, &str> = prepared
        .injection
        .env_vars
        .iter()
        .map(|(k, v)| (k.as_str(), v.expose()))
        .collect();
    assert_eq!(
        env_map.get("MOCHIBA_MCP_TOKEN_EXPIRES_AT"),
        Some(&"4102444800")
    );
    assert!(!env_map.contains_key("MOCHIBA_MCP_CA_FILE"));
    let b64 = env_map
        .get("MOCHIBA_MCP_CA_PEM_B64")
        .expect("firecracker CA PEM base64 env var");
    assert!(!b64.contains('\n'));
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(b64)
        .unwrap();
    assert_eq!(decoded, ca_pem.as_bytes());
    assert!(!home.join(".mochiba/mcp-ca.pem").exists());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn service_tunnels_local_launch_loopback_isolation_and_teardown() {
    use gatehouse_wire::{
        NetworkAccess, NetworkPolicy, NetworkPolicyMode, RuntimeCapability, ServiceProtocol,
        SessionNetworkConfig, TlsInspection, TunnelOperation, TunnelRequest, TunnelTarget,
    };
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct SpawningDriver;
    #[async_trait]
    impl HarnessDriver for SpawningDriver {
        fn kind(&self) -> HarnessKind {
            HarnessKind::Codex
        }
        async fn probe(
            &self,
            _backend: Arc<dyn ExecutionBackend>,
            _request: ProbeRequest,
        ) -> Result<ProbeReport, DriverError> {
            Err(DriverError::Unsupported {
                harness: HarnessKind::Codex,
                operation: "probe",
            })
        }
        async fn launch(
            &self,
            backend: Arc<dyn ExecutionBackend>,
            context: DriverLaunchContext,
        ) -> Result<Arc<dyn HarnessSession>, DriverError> {
            let spec = context.launch_spec(backend.kind(), "/bin/true")?;
            let _process = backend.spawn(spec).await?;
            Ok(Arc::new(StubSession::new(
                context.session_id,
                HarnessKind::Codex,
            )))
        }
    }

    let temporary = tempfile::TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::SendInput,
            SessionAction::Observe,
            SessionAction::Terminal,
            SessionAction::Terminate,
        ])
        .max_sessions(4)
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers.register(Arc::new(SpawningDriver)).unwrap();
    let scripted = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [
            ProcessScript::default(),
            ProcessScript::default(),
            ProcessScript::default(),
            ProcessScript::default(),
        ],
    ));
    let mut backends = BackendRegistry::new();
    backends.register(scripted.clone()).unwrap();

    // Bind a mock dev server and a reserved port on loopback.
    let dev_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dev_port = dev_listener.local_addr().unwrap().port();
    let dev_task = tokio::spawn(async move {
        while let Ok((mut sock, _)) = dev_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 4];
                if sock.read_exact(&mut buf).await.is_ok() {
                    let _ = sock.write_all(&buf).await;
                    let mut hold = [0_u8; 1];
                    let _ = sock.read(&mut hold).await;
                }
            });
        }
    });
    let reserved_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let reserved_port = reserved_listener.local_addr().unwrap().port();

    // Without service_tunnels enabled, requiring ServiceTunnels fails closed.
    let disabled_manager = SessionManager::new(
        policy.clone(),
        drivers.clone(),
        backends.clone(),
        temporary.path().join("sessions-disabled"),
    )
    .unwrap();
    let mut req_disabled = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    required: BTreeSet::from([RuntimeCapability::ServiceTunnels]),
                    network: NetworkAccess::Unrestricted,
                },
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: BTreeSet::from([
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::Terminal,
                SessionAction::Terminate,
            ]),
        },
    };
    assert!(disabled_manager.start(req_disabled.clone()).await.is_err());

    // With service_tunnels enabled, unrestricted and policy-bound local sessions both launch.
    let manager = SessionManager::new(
        policy,
        drivers,
        backends,
        temporary.path().join("sessions-enabled"),
    )
    .unwrap()
    .with_service_tunnels(true)
    .with_reserved_loopback_ports([reserved_port]);

    req_disabled.idempotency_key = CommandId::new();
    let s1 = req_disabled.request.session_id;
    manager.start(req_disabled).await.unwrap();

    // Policy-bound session with empty grants still starts with ServiceTunnels capability.
    let s2 = SessionId::new();
    let s2_env = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: s2,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    required: BTreeSet::from([
                        RuntimeCapability::HttpPolicy,
                        RuntimeCapability::DnsPolicy,
                        RuntimeCapability::ServiceTunnels,
                    ]),
                    network: NetworkAccess::Policy {
                        id: "p1".into(),
                        revision: 1,
                    },
                },
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: BTreeSet::from([
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::Terminal,
                SessionAction::Terminate,
            ]),
        },
    };
    manager
        .start_with_services(
            s2_env,
            crate::SessionServices {
                network: Some(crate::SessionNetwork {
                    config: SessionNetworkConfig {
                        policy: NetworkPolicy {
                            id: "p1".into(),
                            revision: 1,
                            mode: NetworkPolicyMode::DefaultDeny,
                            tls: TlsInspection::Passthrough,
                            allow: vec![],
                            deny: vec![],
                            rules: vec![],
                            placement: gatehouse_wire::EgressPlacement::Auto,
                            socks5_enabled: false,
                            websocket_enabled: false,
                            upstream_proxy: None,
                            audit_mode: gatehouse_wire::EgressAuditMode::Standard,
                            upstream_ca_pems: vec![],
                        },
                        policy_label: None,
                        grants: vec![],
                        prompt_timeout_seconds: Some(30),
                        placement: gatehouse_wire::EgressPlacement::Auto,
                        gatehouse_session_ca_pem: None,
                        egress_bindings: vec![],
                    },
                    bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    prompt_timeout: Duration::from_secs(30),
                    resolver: Arc::new(orch_network::SystemResolver),
                    upstream_ca_pems: vec![],
                    is_tls_interception_enabled: false,
                    is_service_tunnels_enabled: true,
                    dns_servers: vec![],
                    is_cluster_dns_allowed: false,
                    egress: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    // Extract session 2's internal policy proxy port from its launch spec.
    let specs = scripted.specs().await;
    let proxy_url = specs
        .iter()
        .find_map(|spec| {
            spec.environment
                .iter()
                .find(|(k, _)| *k == "HTTP_PROXY")
                .map(|(_, v)| v.expose().to_owned())
        })
        .unwrap();
    let s2_proxy_port = url::Url::parse(&proxy_url).unwrap().port().unwrap();

    let now_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let exp = now_ms + 3_000_000;
    let conn_id = RequestId::new();
    let make_req = |session_id, actor, grant_id, port| {
        let target = TunnelTarget::SessionLoopback {
            port,
            protocol: ServiceProtocol::Http,
        };
        let req = TunnelRequest {
            stream_id: RequestId::new(),
            session_id,
            actor_id: actor,
            operation: TunnelOperation::Open {
                grant_id,
                target: target.clone(),
                expires_at_unix_ms: exp,
            },
        };
        (req, target)
    };

    // Session 1 cannot dial reserved Gatehouse listener port, privileged port, or session 2's proxy port.
    for blocked in [reserved_port, s2_proxy_port, 80] {
        let g = RequestId::new();
        let (req, target) = make_req(s1, actor_id, g, blocked);
        assert!(
            manager
                .tunnel_connect("orch-1", conn_id, &req, g, &target, exp)
                .await
                .is_err(),
            "expected blocked port {blocked} to fail"
        );
    }
    // Non-owner is rejected.
    let g_other = RequestId::new();
    let (req_other, target_other) = make_req(s1, ActorId::new(), g_other, dev_port);
    assert!(
        manager
            .tunnel_connect("orch-1", conn_id, &req_other, g_other, &target_other, exp)
            .await
            .is_err()
    );

    // Owner succeeds against loopback dev server; tunnel_revoke tears down live stream immediately.
    let grant_id = RequestId::new();
    let (req, target) = make_req(s1, actor_id, grant_id, dev_port);
    let mut stream = manager
        .tunnel_connect("orch-1", conn_id, &req, grant_id, &target, exp)
        .await
        .unwrap();
    stream.write_all(b"echo").await.unwrap();
    let mut reply = [0_u8; 4];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"echo");
    manager.tunnel_revoke(actor_id, s1, grant_id).await.unwrap();
    let mut closed = [0_u8; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut closed))
            .await
            .unwrap()
            .unwrap(),
        0
    );

    // close_tunnels revokes live streams on control disconnect without locking out future grants.
    let grant_id_2 = RequestId::new();
    let (req2, target2) = make_req(s1, actor_id, grant_id_2, dev_port);
    let mut stream2 = manager
        .tunnel_connect("orch-1", conn_id, &req2, grant_id_2, &target2, exp)
        .await
        .unwrap();
    manager.close_tunnels().await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream2.read(&mut closed))
            .await
            .unwrap()
            .unwrap(),
        0
    );

    // Terminate session cleans up cleanly and rejects subsequent tunnel opens.
    manager
        .send_command(CommandEnvelope {
            actor_id,
            session_id: s1,
            command_id: CommandId::new(),
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    let g_after = RequestId::new();
    let (req_after, target_after) = make_req(s1, actor_id, g_after, dev_port);
    assert!(
        manager
            .tunnel_connect("orch-1", conn_id, &req_after, g_after, &target_after, exp)
            .await
            .is_err()
    );
    manager.ensure_stopped().await.unwrap();
    dev_task.abort();
    drop(reserved_listener);
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn session_manager_tunnel_connect_service_grant_enforces_binding_and_teardown() {
    use gatehouse_wire::{
        DestinationPattern, NetworkAccess, NetworkPolicy, NetworkPolicyMode, NetworkRule,
        RuntimeCapability, ServiceGrant, ServiceProtocol, SessionNetworkConfig, TlsInspection,
        TunnelOperation, TunnelRequest, TunnelTarget,
    };
    use std::net::{IpAddr, Ipv4Addr};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct LoopbackResolver;
    #[async_trait::async_trait]
    impl orch_network::Resolver for LoopbackResolver {
        async fn resolve(&self, _host: &str) -> Result<Vec<IpAddr>, orch_network::NetworkError> {
            Ok(vec![IpAddr::V4(Ipv4Addr::LOCALHOST)])
        }
    }

    let echo_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_port = echo_listener.local_addr().unwrap().port();
    let echo_task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = echo_listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0_u8; 64];
                while let Ok(n) = stream.read(&mut buf).await {
                    if n == 0 || stream.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
            });
        }
    });

    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_harnesses([HarnessKind::Codex])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::Terminal,
            SessionAction::Terminate,
        ])
        .max_sessions(2)
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let scripted = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let mut backends = BackendRegistry::new();
    backends.register(scripted).unwrap();
    let manager = SessionManager::new(policy, drivers, backends, dir.path().join("sessions"))
        .unwrap()
        .with_service_tunnels(true);

    let now_ms = u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap();
    let session_id = SessionId::new();
    let env = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    required: BTreeSet::from([
                        RuntimeCapability::HttpPolicy,
                        RuntimeCapability::DnsPolicy,
                        RuntimeCapability::ServiceTunnels,
                    ]),
                    network: NetworkAccess::Policy {
                        id: "pol-svc".into(),
                        revision: 2,
                    },
                },
                ..Default::default()
            },
            assets: vec![],
            allowed_actions: BTreeSet::from([
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::Terminal,
                SessionAction::Terminate,
            ]),
        },
    };
    let grant = ServiceGrant {
        id: "tun-svc".into(),
        owner_id: actor_id,
        session_id,
        policy_id: "pol-svc".into(),
        policy_revision: 2,
        host: "127.0.0.1".into(),
        port: echo_port,
        protocol: ServiceProtocol::Tcp,
        route: gatehouse_wire::TunnelRoute::Orchestrator,
        expires_at_unix_ms: now_ms + 3_600_000,
    };
    let net_config = SessionNetworkConfig {
        policy: NetworkPolicy {
            id: "pol-svc".into(),
            revision: 2,
            mode: NetworkPolicyMode::DefaultDeny,
            tls: TlsInspection::Passthrough,
            allow: vec![NetworkRule {
                destination: DestinationPattern::Ip {
                    address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                },
                protocol: ServiceProtocol::Tcp,
                ports: vec![echo_port],
            }],
            deny: vec![],
            rules: vec![],
            placement: gatehouse_wire::EgressPlacement::Auto,
            socks5_enabled: false,
            websocket_enabled: false,
            upstream_proxy: None,
            audit_mode: gatehouse_wire::EgressAuditMode::Standard,
            upstream_ca_pems: vec![],
        },
        policy_label: None,
        grants: vec![grant],
        prompt_timeout_seconds: Some(30),
        placement: gatehouse_wire::EgressPlacement::Auto,
        gatehouse_session_ca_pem: None,
        egress_bindings: vec![],
    };
    manager
        .start_with_services(
            env,
            crate::SessionServices {
                network: Some(crate::SessionNetwork {
                    config: net_config,
                    bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                    prompt_timeout: Duration::from_secs(30),
                    resolver: Arc::new(LoopbackResolver),
                    upstream_ca_pems: vec![],
                    is_tls_interception_enabled: false,
                    is_service_tunnels_enabled: true,
                    dns_servers: vec![],
                    is_cluster_dns_allowed: false,
                    egress: None,
                }),
                ..Default::default()
            },
        )
        .await
        .unwrap();

    let exp = now_ms + 3_000_000;
    let conn_id = RequestId::new();
    let make_grant_req = |policy_id: &str, policy_revision: u64, port: u16| {
        let grant_id = RequestId::new();
        let target = TunnelTarget::ServiceGrant {
            tunnel_id: "tun-svc".into(),
            policy_id: policy_id.into(),
            policy_revision,
            port,
            protocol: ServiceProtocol::Tcp,
        };
        let req = TunnelRequest {
            stream_id: RequestId::new(),
            session_id,
            actor_id,
            operation: TunnelOperation::Open {
                grant_id,
                target: target.clone(),
                expires_at_unix_ms: exp,
            },
        };
        (grant_id, req, target)
    };

    // Mismatched policy_id, policy_revision, or port is rejected.
    for (bad_pol, bad_rev, bad_port) in [
        ("other-pol", 2, echo_port),
        ("pol-svc", 3, echo_port),
        ("pol-svc", 2, echo_port.saturating_add(1)),
    ] {
        let (gid, req, target) = make_grant_req(bad_pol, bad_rev, bad_port);
        assert!(
            manager
                .tunnel_connect("orch-1", conn_id, &req, gid, &target, exp)
                .await
                .is_err()
        );
    }

    // Exact match connects and echoes bytes, then terminates immediately on Terminate.
    let (gid, req, target) = make_grant_req("pol-svc", 2, echo_port);
    let mut stream = manager
        .tunnel_connect("orch-1", conn_id, &req, gid, &target, exp)
        .await
        .unwrap();
    stream.write_all(b"ping").await.unwrap();
    let mut reply = [0_u8; 4];
    stream.read_exact(&mut reply).await.unwrap();
    assert_eq!(&reply, b"ping");

    manager
        .send_command(CommandEnvelope {
            actor_id,
            session_id,
            command_id: CommandId::new(),
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    let mut eof = [0_u8; 1];
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(2), stream.read(&mut eof))
            .await
            .unwrap()
            .unwrap(),
        0
    );
    manager.ensure_stopped().await.unwrap();
    echo_task.abort();
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn external_mcp_redeems_leases_enforces_network_access_and_shuts_down_proxies() {
    struct StaticExternalBroker(orch_runtime::SecretString);
    impl orch_secrets::CredentialBroker for StaticExternalBroker {
        fn redeem(
            &self,
            _lease: &gatehouse_wire::CredentialLease,
            _scope: &orch_secrets::SessionCredentialScope,
            _now: u64,
        ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
            Ok(self.0.clone())
        }
    }

    let dir = short_tempdir();
    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let driver = Arc::new(StubDriver::new(HarnessKind::Claude));
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_harnesses([HarnessKind::Claude])
        .allowed_profiles([profile_id])
        .allowed_backends([BackendKind::Local])
        .allowed_actions([SessionAction::Start, SessionAction::Terminate])
        .build()
        .unwrap();
    let manager = SessionManager::new(policy, drivers, backends, dir.path().join("homes")).unwrap();

    // 1. NetworkAccess::Disabled rejects external HTTP MCP fail-closed.
    let denied_session = SessionId::new();
    let denied_env = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: denied_session,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions {
                runtime: gatehouse_wire::RuntimeConstraints {
                    network: gatehouse_wire::NetworkAccess::Disabled,
                    ..Default::default()
                },
                ..Default::default()
            },
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate].into(),
        },
    };
    let http_desc = |session_id: SessionId| gatehouse_wire::ExternalMcpLaunchDescriptor {
        id: "linear-mcp".into(),
        transport: gatehouse_wire::ExternalMcpTransport::StreamableHttp {
            url: "https://mcp.linear.example.com/mcp".into(),
        },
        env_leases: Vec::new(),
        header_leases: vec![gatehouse_wire::ExternalMcpHeaderLease {
            header_name: "Authorization".into(),
            value_prefix: Some("Bearer ".into()),
            lease: gatehouse_wire::CredentialLease {
                credential_id: "cred_linear".into(),
                version: 1,
                actor_id,
                session_id,
                orchestrator_id: "orch-1".into(),
                profile_id,
                harness: HarnessKind::Claude,
                environment_name: "MCP_HEADER_AUTHORIZATION".into(),
                purpose: gatehouse_wire::CredentialPurpose::McpServer,
                recipient: "mcp:linear-mcp".into(),
                expires_at_unix_seconds: u64::MAX,
            },
        }],
        allowed_tools: vec!["list_issues".into()],
        denied_tools: Vec::new(),
        timeout_seconds: 30,
    };
    let denied_services = crate::SessionServices {
        external_mcp: Some(crate::SessionExternalMcp {
            broker: Some(Arc::new(StaticExternalBroker(
                orch_runtime::SecretString::new("secret-token"),
            ))),
            scope: orch_secrets::SessionCredentialScope {
                actor_id,
                session_id: denied_session,
                orchestrator_id: "orch-1".into(),
                profile_id,
                harness: HarnessKind::Claude,
            },
            descriptors: vec![http_desc(denied_session)],
            bridge_executable: Some("/usr/local/bin/gatehouse".into()),
        }),
        ..Default::default()
    };
    assert!(matches!(
        manager
            .start_with_services(denied_env, denied_services)
            .await,
        Err(CoreError::Unauthorized(_))
    ));

    // 2. Unrestricted local launch redeems lease via spawn_blocking, starts loopback proxy, and cleans up on Terminate.
    let ok_session = SessionId::new();
    let ok_env = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: ok_session,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate].into(),
        },
    };
    let ok_services = crate::SessionServices {
        external_mcp: Some(crate::SessionExternalMcp {
            broker: Some(Arc::new(StaticExternalBroker(
                orch_runtime::SecretString::new("upstream-vault-secret"),
            ))),
            scope: orch_secrets::SessionCredentialScope {
                actor_id,
                session_id: ok_session,
                orchestrator_id: "orch-1".into(),
                profile_id,
                harness: HarnessKind::Claude,
            },
            descriptors: vec![http_desc(ok_session)],
            bridge_executable: Some("/usr/local/bin/gatehouse".into()),
        }),
        ..Default::default()
    };
    manager
        .start_with_services(ok_env, ok_services)
        .await
        .unwrap();
    let launches = driver.launches().await;
    assert_eq!(launches.len(), 1);
    assert_eq!(launches[0].external_mcp_servers.len(), 1);
    let injected = &launches[0].external_mcp_servers[0];
    assert_eq!(injected.id, "linear-mcp");
    // Host-side proxy keeps upstream Vault secret out of harness env vars!
    assert!(
        !injected
            .env_vars
            .iter()
            .any(|(_, v)| v.expose() == "upstream-vault-secret")
    );
    manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id: ok_session,
            actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    assert_eq!(manager.session_count().await, 0);
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn external_mcp_stdio_is_host_isolated_compact_uds_and_remote_fails_closed() {
    struct StaticExternalBroker(orch_runtime::SecretString);
    impl orch_secrets::CredentialBroker for StaticExternalBroker {
        fn redeem(
            &self,
            _lease: &gatehouse_wire::CredentialLease,
            _scope: &orch_secrets::SessionCredentialScope,
            _now: u64,
        ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
            Ok(self.0.clone())
        }
    }

    let dir = short_tempdir();
    let workspace = dir.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let driver = Arc::new(StubDriver::new(HarnessKind::Claude));
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Docker, [])))
        .unwrap();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Kubernetes, [])))
        .unwrap();
    let allowed_image = format!("registry.example.test/agent@sha256:{}", "a".repeat(64));
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_harnesses([HarnessKind::Claude])
        .allowed_profiles([profile_id])
        .allowed_backends([
            BackendKind::Local,
            BackendKind::Docker,
            BackendKind::Kubernetes,
        ])
        .allowed_images([allowed_image.clone()])
        .allowed_actions([SessionAction::Start, SessionAction::Terminate])
        .build()
        .unwrap();
    let manager = SessionManager::new(policy, drivers, backends, dir.path().join("homes")).unwrap();

    // 1. Stdio external MCP with a 64-byte server ID on Docker uses compact ext-0.sock and never leaks Vault secrets or filter configs into harness env!
    let long_id = "a".repeat(64);
    let docker_session = SessionId::new();
    let stdio_desc = |session_id: SessionId| gatehouse_wire::ExternalMcpLaunchDescriptor {
        id: long_id.clone(),
        transport: gatehouse_wire::ExternalMcpTransport::Stdio {
            command: "/usr/local/bin/git-mcp".into(),
            args: vec!["--read-only".into()],
        },
        env_leases: vec![gatehouse_wire::ExternalMcpEnvLease {
            env_name: "GITHUB_TOKEN".into(),
            lease: gatehouse_wire::CredentialLease {
                credential_id: "cred_gh".into(),
                version: 1,
                actor_id,
                session_id,
                orchestrator_id: "orch-1".into(),
                profile_id,
                harness: HarnessKind::Claude,
                environment_name: "GITHUB_TOKEN".into(),
                purpose: gatehouse_wire::CredentialPurpose::McpServer,
                recipient: format!("mcp:{long_id}"),
                expires_at_unix_seconds: u64::MAX,
            },
        }],
        header_leases: Vec::new(),
        allowed_tools: vec!["git_status".into()],
        denied_tools: vec!["git_push".into()],
        timeout_seconds: 30,
    };
    let make_services = |session_id: SessionId| crate::SessionServices {
        external_mcp: Some(crate::SessionExternalMcp {
            broker: Some(Arc::new(StaticExternalBroker(
                orch_runtime::SecretString::new("ghp_host_only_secret"),
            ))),
            scope: orch_secrets::SessionCredentialScope {
                actor_id,
                session_id,
                orchestrator_id: "orch-1".into(),
                profile_id,
                harness: HarnessKind::Claude,
            },
            descriptors: vec![stdio_desc(session_id)],
            bridge_executable: Some("/usr/local/bin/gatehouse".into()),
        }),
        ..Default::default()
    };
    #[cfg(unix)]
    let (uid, gid) = (
        nix::unistd::geteuid().as_raw(),
        nix::unistd::getegid().as_raw(),
    );
    #[cfg(not(unix))]
    let (uid, gid) = (1000, 1000);
    let docker_env = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: docker_session,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Docker {
                image: allowed_image.clone(),
                uid,
                gid,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate].into(),
        },
    };
    manager
        .start_with_services(docker_env, make_services(docker_session))
        .await
        .unwrap();
    let launches = driver.launches().await;
    assert_eq!(launches.len(), 1);
    let injected = &launches[0].external_mcp_servers[0];
    assert!(
        !injected
            .env_vars
            .iter()
            .any(|(k, v)| k.starts_with("MOCHIBA_EXT_MCP_SECRET_")
                || k.starts_with("MOCHIBA_EXT_MCP_CFG_")
                || v.expose().contains("ghp_host_only_secret"))
    );
    match &injected.transport {
        orch_driver::McpBridgeTransport::Stdio { args, .. } => {
            assert!(args.contains(&"/home/agent/.mcp/ext-0.sock".to_owned()));
        }
        other @ orch_driver::McpBridgeTransport::Http { .. } => {
            panic!("expected stdio raw-proxy transport, got {other:?}")
        }
    }
    manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id: docker_session,
            actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
    assert!(
        !dir.path()
            .join("homes")
            .join(docker_session.to_string())
            .join(".mcp/ext-0.sock")
            .exists()
    );

    // 2. Remote backend (Kubernetes) fails closed for external MCP so secrets never enter harness env.
    let k8s_session = SessionId::new();
    let k8s_env = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: k8s_session,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Claude,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Kubernetes {
                image: allowed_image,
                uid: 1000,
                gid: 1000,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate].into(),
        },
    };
    assert!(matches!(
        manager
            .start_with_services(k8s_env, make_services(k8s_session))
            .await,
        Err(CoreError::Unauthorized(_))
    ));

    // 3. Dial-time IP/CIDR policy deny check blocks denied CIDR IPs.
    let net_policy = gatehouse_wire::NetworkPolicy {
        id: "deny-cidr".into(),
        revision: 1,
        mode: gatehouse_wire::NetworkPolicyMode::DefaultAllow,
        tls: gatehouse_wire::TlsInspection::Passthrough,
        allow: Vec::new(),
        deny: vec![gatehouse_wire::NetworkRule {
            protocol: gatehouse_wire::ServiceProtocol::Https,
            ports: vec![443],
            destination: gatehouse_wire::DestinationPattern::Cidr {
                address: "93.184.216.0".parse().unwrap(),
                prefix: 24,
            },
        }],
        rules: vec![],
        placement: gatehouse_wire::EgressPlacement::Auto,
        socks5_enabled: false,
        websocket_enabled: false,
        upstream_proxy: None,
        audit_mode: gatehouse_wire::EgressAuditMode::Standard,
        upstream_ca_pems: vec![],
    };
    let check = crate::manager::external_mcp_policy::ip_allow_check_for_policy(&net_policy, 443);
    assert!(!check("93.184.216.34".parse().unwrap()));
    assert!(check("1.1.1.1".parse().unwrap()));
}

#[tokio::test]
async fn bwrap_session_authorizes_uses_uds_mcp_bridge_and_enforces_loopback_bind() {
    let dir = tempfile::Builder::new()
        .prefix("bwcore")
        .tempdir_in("/tmp")
        .unwrap();
    let workspace = dir.path().join("ws");
    let homes = dir.path().join("homes");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&homes).unwrap();

    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_backends([BackendKind::Bwrap])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::BrowseFiles,
            SessionAction::WriteFiles,
            SessionAction::Observe,
            SessionAction::Terminate,
        ])
        .max_sessions(4)
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let scripted = Arc::new(ScriptedBackend::new(BackendKind::Bwrap, []));
    let mut backends = BackendRegistry::new();
    backends.register(scripted).unwrap();
    let manager = SessionManager::new(policy, drivers, backends, homes.clone()).unwrap();

    let session_id = SessionId::new();
    let envelope = StartSessionEnvelope {
        actor_id,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id,
            owner_id: actor_id,
            profile_id,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Bwrap,
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [
                SessionAction::Start,
                SessionAction::BrowseFiles,
                SessionAction::WriteFiles,
                SessionAction::Observe,
                SessionAction::Terminate,
            ]
            .into(),
        },
    };

    // Prepare UDS MCP bridge for Bwrap and verify /home/agent/.mcp/bridge.sock.
    let home = homes.join("mcp-test");
    fs::create_dir_all(&home).unwrap();
    let service = crate::AgentToolsSessionService {
        upstream: Arc::new(DummyMcpUpstream),
        direct_token: None,
        direct_expires_at: None,
        direct_endpoint: None,
        direct_ca_file: None,
        bridge_executable: "gatehouse".into(),
    };
    let prepared = crate::manager::mcp_bridge::prepare_mcp_bridge(
        service,
        &envelope,
        &home,
        BackendKind::Bwrap,
    )
    .await
    .unwrap();
    let env_map: std::collections::BTreeMap<&str, &str> = prepared
        .injection
        .env_vars
        .iter()
        .map(|(k, v)| (k.as_str(), v.expose()))
        .collect();
    assert_eq!(
        env_map.get("MOCHIBA_MCP_SOCKET"),
        Some(&"/home/agent/.mcp/bridge.sock")
    );
    drop(prepared);

    // Start session through SessionManager with ExecutionTarget::Bwrap.
    let started = manager.start(envelope).await.unwrap();
    assert_eq!(started.session_id, session_id);
    let _ = manager
        .send_command(CommandEnvelope {
            command_id: CommandId::new(),
            session_id: started.session_id,
            actor_id,
            command: HarnessCommand::Terminate,
        })
        .await
        .unwrap();
}
