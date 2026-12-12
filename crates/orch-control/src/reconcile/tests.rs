use super::state::ReplayState;
use crate::{ClientMessage, ControlError};

#[test]
fn replay_buffer_bounds_and_acknowledgments_are_checked() {
    let mut state = ReplayState::default();
    let message = ClientMessage::AssignmentResult {
        sequence: 1,
        is_success: true,
        failure: None,
    };
    state.push(message.clone(), 1, 1024).unwrap();
    assert!(matches!(
        state.push(message, 1, 1024),
        Err(ControlError::Backpressure)
    ));
    assert!(state.acknowledge(2).is_err());
    state.acknowledge(1).unwrap();
    assert!(state.pending.is_empty());
    assert_eq!(state.bytes, 0);
    assert!(state.acknowledge(0).is_err());
}

use crate::{
    ControlConnection, ControlConnector, ControlLoop, ControlLoopConfig, Heartbeat, ServerMessage,
};
use async_trait::async_trait;
use gatehouse_wire::{
    ActorId, CommandId, ExecutionTarget, HarnessKind, HarnessOptions, ProfileId, SessionAction,
    SessionId, SessionIdentity, StartSessionEnvelope, StartSessionRequest,
};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_runtime::BackendKind;
use orch_testkit::{ScriptedBackend, StubDriver};
use std::collections::{BTreeSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct MockConnector {
    streams: Mutex<VecDeque<VecDeque<ServerMessage>>>,
    sent: Arc<Mutex<Vec<ClientMessage>>>,
}
struct MockConnection {
    messages: VecDeque<ServerMessage>,
    sent: Arc<Mutex<Vec<ClientMessage>>>,
}
#[async_trait]
impl ControlConnector for MockConnector {
    async fn connect(
        &self,
        hello: ClientMessage,
    ) -> Result<Box<dyn ControlConnection>, ControlError> {
        self.sent.lock().unwrap().push(hello);
        let messages = self
            .streams
            .lock()
            .unwrap()
            .pop_front()
            .ok_or(ControlError::Unauthorized)?;
        Ok(Box::new(MockConnection {
            messages,
            sent: self.sent.clone(),
        }))
    }
}
#[async_trait]
impl ControlConnection for MockConnection {
    async fn send(&mut self, message: ClientMessage) -> Result<(), ControlError> {
        self.sent.lock().unwrap().push(message);
        Ok(())
    }
    async fn receive(&mut self) -> Result<Option<ServerMessage>, ControlError> {
        Ok(self.messages.pop_front())
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn reconnect_replays_receipts_without_relaunching_and_rejects_expired_work() {
    let temporary = tempfile::TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let policy = replay_policy(&workspace, profile);
    let driver = Arc::new(StubDriver::new(HarnessKind::Codex));
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap(),
    );
    let actor = ActorId::new();
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor,
            profile_id: profile,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::Terminate,
            ]
            .into_iter()
            .collect(),
        },
    };
    let start = ServerMessage::Start {
        traceparent: None,
        workspace_from: None,
        workspace: None,
        credentials: vec![],
        remote_assets: vec![],
        network: None,
        agent_tools: None,
        external_mcp_servers: Vec::new(),
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        envelope: Box::new(envelope.clone()),
    };
    let expired = ServerMessage::Start {
        traceparent: None,
        workspace_from: None,
        workspace: None,
        credentials: vec![],
        remote_assets: vec![],
        network: None,
        agent_tools: None,
        external_mcp_servers: Vec::new(),
        sequence: 2,
        expires_at_unix_seconds: 1,
        envelope: Box::new(envelope),
    };
    let sent = Arc::new(Mutex::new(Vec::new()));
    let connector = Arc::new(MockConnector {
        streams: Mutex::new(VecDeque::from([
            VecDeque::from([start.clone()]),
            VecDeque::from([start, expired, ServerMessage::Drain]),
        ])),
        sent: sent.clone(),
    });
    let config = loop_config();
    let control = ControlLoop::new(connector, manager.clone(), config).unwrap();
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    control.run(shutdown).await.unwrap();
    assert_eq!(driver.launches().await.len(), 1);
    assert_eq!(manager.session_count().await, 0);
    let sent = sent.lock().unwrap();
    assert_eq!(
        sent.iter()
            .filter(|message| matches!(
                message,
                ClientMessage::AssignmentResult {
                    sequence: 1,
                    is_success: true,
                    ..
                }
            ))
            .count(),
        2
    );
    assert!(sent.iter().any(|message| matches!(
        message,
        ClientMessage::AssignmentResult {
            sequence: 2,
            is_success: false,
            ..
        }
    )));
    assert!(sent.iter().any(|message| matches!(
        message,
        ClientMessage::Hello {
            acknowledged_assignment: 1,
            ..
        }
    )));
}

fn loop_config() -> ControlLoopConfig {
    ControlLoopConfig {
        heartbeat: Heartbeat {
            runtime_backend: None,
            runtime_report: None,
            workspace_git_origins: Vec::new(),
            is_workspace_git_credentials_available: false,
            is_workspace_git_ssh_known_hosts_available: false,
            supports_staged_git_workspaces: false,
            shared_storage_roots: std::collections::BTreeMap::new(),
            orchestrator_id: "orch-1".into(),
            version: "test".into(),
            capabilities: BTreeSet::new(),
            acp_agents: Vec::new(),
            capacity: 1,
        },
        heartbeat_interval: Duration::from_secs(1),
        reconnect_delay: Duration::from_millis(10),
        max_pending_events: 16,
        max_pending_bytes: 65_536,
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn filesystem_receipts_survive_spool_reload_and_uncertain_create_is_never_reexecuted() {
    use crate::{FilesystemFailure, FilesystemOutcome};
    use gatehouse_wire::{FilesystemRequest, RequestId};
    use sha2::{Digest, Sha256};
    let (root, control, request) = filesystem_fixture(true).await;
    let workspace = root.path().join("workspace");
    let mut state = ReplayState {
        spool: control.spool.clone(),
        ..ReplayState::default()
    };
    let assignment = ServerMessage::Filesystem {
        traceparent: None,
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        request: request.clone(),
    };
    let (events, _) = tokio::sync::mpsc::channel(1);
    let (egress_tx, _) = tokio::sync::mpsc::channel(1);
    let mut tasks = tokio::task::JoinSet::new();
    let first = control
        .dispatch(
            assignment.clone(),
            &events,
            &egress_tx,
            &mut tasks,
            &mut state,
        )
        .await
        .unwrap();
    assert!(matches!(
        &first,
        ClientMessage::FilesystemResult {
            outcome: FilesystemOutcome::Success { .. },
            ..
        }
    ));
    std::fs::write(workspace.join("created"), "agent changed").unwrap();
    let mut restored = control.spool.as_ref().unwrap().load().unwrap();
    let replay = control
        .dispatch(assignment, &events, &egress_tx, &mut tasks, &mut restored)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(replay).unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("created")).unwrap(),
        "agent changed"
    );
    let uncertain = ServerMessage::Filesystem {
        traceparent: None,
        sequence: 2,
        expires_at_unix_seconds: u64::MAX,
        request: FilesystemRequest {
            request_id: RequestId::new(),
            path: "uncertain".into(),
            ..request
        },
    };
    state.intent = Some((
        2,
        Sha256::digest(serde_json::to_vec(&uncertain).unwrap()).into(),
    ));
    state.persist().unwrap();
    std::fs::write(workspace.join("uncertain"), "may have committed").unwrap();
    let mut recovered = control.spool.as_ref().unwrap().load().unwrap();
    recovered.recover_intent().unwrap();
    let result = control
        .dispatch(uncertain, &events, &egress_tx, &mut tasks, &mut recovered)
        .await
        .unwrap();
    assert!(matches!(
        result,
        ClientMessage::FilesystemResult {
            outcome: FilesystemOutcome::Failed {
                reason: FilesystemFailure::Indeterminate
            },
            ..
        }
    ));
    assert_eq!(
        std::fs::read_to_string(workspace.join("uncertain")).unwrap(),
        "may have committed"
    );
    control.manager.ensure_stopped().await.unwrap();
}

#[cfg(target_os = "linux")]
async fn filesystem_fixture(
    is_write_allowed: bool,
) -> (
    tempfile::TempDir,
    ControlLoop,
    gatehouse_wire::FilesystemRequest,
) {
    use gatehouse_wire::{FilesystemOperation, FilesystemRequest, RequestId};
    let root = tempfile::tempdir_in("/dev/shm").unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let actor = ActorId::new();
    let session = SessionId::new();
    let mut actions = BTreeSet::from([
        SessionAction::Start,
        SessionAction::Observe,
        SessionAction::Terminate,
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
    ]);
    if !is_write_allowed {
        actions.remove(&SessionAction::WriteFiles);
    }
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_profiles([profile])
        .allowed_actions(actions.clone())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, root.path().join("sessions")).unwrap(),
    );
    manager
        .start(StartSessionEnvelope {
            actor_id: actor,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: session,
                owner_id: actor,
                profile_id: profile,
                harness: HarnessKind::Codex,
                workspace: workspace.to_string_lossy().into_owned(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options: HarnessOptions::default(),
                assets: vec![],
                allowed_actions: actions,
            },
        })
        .await
        .unwrap();
    let connector = Arc::new(MockConnector {
        streams: Mutex::new(VecDeque::new()),
        sent: Arc::new(Mutex::new(Vec::new())),
    });
    let control = ControlLoop::new(connector, manager.clone(), loop_config())
        .unwrap()
        .with_spool(
            root.path().join("spool"),
            crate::SpoolIdentity {
                orchestrator_id: "orch-1".into(),
                profile_id: profile,
                endpoint: "https://localhost:443".into(),
            },
        )
        .unwrap();
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: actor,
        session_id: session,
        root_id: "workspace".into(),
        path: "created".into(),
        operation: FilesystemOperation::Create {
            bytes: b"original".to_vec(),
        },
    };
    (root, control, request)
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn editor_write_receipt_replay_never_overwrites_later_agent_changes() {
    use crate::FilesystemOutcome;
    use gatehouse_wire::{FilesystemOperation, FilesystemResponse, RequestId};
    let (root, control, create) = filesystem_fixture(true).await;
    let mut state = ReplayState {
        spool: control.spool.clone(),
        ..ReplayState::default()
    };
    let (events, _) = tokio::sync::mpsc::channel(1);
    let mut tasks = tokio::task::JoinSet::new();
    let response = control.manager.filesystem(create.clone()).await.unwrap();
    let FilesystemResponse::Created { entry } = response else {
        panic!("created")
    };
    let write = gatehouse_wire::FilesystemRequest {
        request_id: RequestId::new(),
        operation: FilesystemOperation::Write {
            bytes: b"editor".to_vec(),
            expected_version: entry.version,
        },
        ..create
    };
    let assignment = ServerMessage::Filesystem {
        traceparent: None,
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        request: write,
    };
    let (egress_tx, _) = tokio::sync::mpsc::channel(1);
    let first = control
        .dispatch(
            assignment.clone(),
            &events,
            &egress_tx,
            &mut tasks,
            &mut state,
        )
        .await
        .unwrap();
    assert!(matches!(
        &first,
        ClientMessage::FilesystemResult {
            outcome: FilesystemOutcome::Success {
                response: FilesystemResponse::Written { .. }
            },
            ..
        }
    ));
    let path = root.path().join("workspace/created");
    std::fs::write(&path, b"later agent content").unwrap();
    let mut restored = control.spool.as_ref().unwrap().load().unwrap();
    let replay = control
        .dispatch(assignment, &events, &egress_tx, &mut tasks, &mut restored)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        serde_json::to_value(replay).unwrap()
    );
    assert_eq!(std::fs::read(path).unwrap(), b"later agent content");
    control.manager.ensure_stopped().await.unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn editor_requires_explicit_write_grant_at_orchestrator() {
    use gatehouse_wire::FilesystemOperation;
    let (_root, control, request) = filesystem_fixture(false).await;
    let denied = control
        .manager
        .filesystem(gatehouse_wire::FilesystemRequest {
            operation: FilesystemOperation::Write {
                bytes: vec![],
                expected_version: "stale".into(),
            },
            ..request
        })
        .await;
    assert!(matches!(denied, Err(orch_core::CoreError::Unauthorized(_))));
    control.manager.ensure_stopped().await.unwrap();
}

fn replay_policy(workspace: &std::path::Path, profile: ProfileId) -> orch_core::OrchestratorPolicy {
    PolicyBuilder::new([workspace.to_path_buf()])
        .unwrap()
        .allowed_profiles([profile])
        .build()
        .unwrap()
}

struct InteractiveConnection {
    incoming: tokio::sync::mpsc::Receiver<ServerMessage>,
    outgoing: tokio::sync::mpsc::Sender<ClientMessage>,
}

struct InteractiveConnector {
    connection: Mutex<Option<InteractiveConnection>>,
}

#[async_trait]
impl ControlConnector for InteractiveConnector {
    async fn connect(
        &self,
        _hello: ClientMessage,
    ) -> Result<Box<dyn ControlConnection>, ControlError> {
        let conn = self
            .connection
            .lock()
            .unwrap()
            .take()
            .ok_or(ControlError::Unauthorized)?;
        Ok(Box::new(conn))
    }
}

#[async_trait]
impl ControlConnection for InteractiveConnection {
    async fn send(&mut self, message: ClientMessage) -> Result<(), ControlError> {
        self.outgoing
            .send(message)
            .await
            .map_err(|_| ControlError::Unavailable)
    }
    async fn receive(&mut self) -> Result<Option<ServerMessage>, ControlError> {
        Ok(self.incoming.recv().await)
    }
}

fn usage_start_message(
    actor: ActorId,
    session_id: SessionId,
    profile: ProfileId,
    workspace: &std::path::Path,
) -> ServerMessage {
    ServerMessage::Start {
        traceparent: None,
        workspace_from: None,
        workspace: None,
        credentials: vec![],
        remote_assets: vec![],
        network: None,
        agent_tools: None,
        external_mcp_servers: Vec::new(),
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        envelope: Box::new(StartSessionEnvelope {
            actor_id: actor,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id,
                owner_id: actor,
                profile_id: profile,
                harness: HarnessKind::Codex,
                workspace: workspace.to_string_lossy().into_owned(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options: HarnessOptions::default(),
                assets: vec![],
                allowed_actions: [
                    SessionAction::Start,
                    SessionAction::Observe,
                    SessionAction::Terminate,
                ]
                .into_iter()
                .collect(),
            },
        }),
    }
}

struct UsageEmittingDriver {
    inner: StubDriver,
    usage: gatehouse_wire::HarnessEvent,
}

#[async_trait]
impl orch_driver::HarnessDriver for UsageEmittingDriver {
    fn kind(&self) -> HarnessKind {
        self.inner.kind()
    }
    async fn probe(
        &self,
        backend: Arc<dyn orch_runtime::ExecutionBackend>,
        request: orch_driver::ProbeRequest,
    ) -> Result<orch_driver::ProbeReport, orch_driver::DriverError> {
        self.inner.probe(backend, request).await
    }
    async fn launch(
        &self,
        backend: Arc<dyn orch_runtime::ExecutionBackend>,
        context: orch_driver::DriverLaunchContext,
    ) -> Result<Arc<dyn orch_driver::HarnessSession>, orch_driver::DriverError> {
        let session = self.inner.launch(backend, context).await?;
        self.inner
            .last_session()
            .await
            .unwrap()
            .push_event(self.usage.clone())
            .await;
        Ok(session)
    }
}

#[tokio::test]
async fn control_loop_compacts_usage_journal_after_event_acknowledgement() {
    let temporary = tempfile::TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let policy = replay_policy(&workspace, profile);
    let usage = gatehouse_wire::HarnessEvent::UsageObserved {
        turn_id: gatehouse_wire::TurnId::new(),
        observation: gatehouse_wire::UsageObservation {
            source: gatehouse_wire::UsageSource::Codex,
            scope_id: "thread-1".into(),
            epoch: "thread-1".into(),
            mode: gatehouse_wire::CounterMode::Cumulative,
            is_final: false,
            tokens: gatehouse_wire::TokenCounts {
                input: Some(42),
                output: Some(8),
                ..Default::default()
            },
        },
    };
    let driver = Arc::new(UsageEmittingDriver {
        inner: StubDriver::new(HarnessKind::Codex),
        usage,
    });
    let mut drivers = DriverRegistry::new();
    drivers.register(driver).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let manager = Arc::new(
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap(),
    );
    let actor = ActorId::new();
    let session_id = SessionId::new();
    let start = usage_start_message(actor, session_id, profile, &workspace);
    let (to_loop, incoming) = tokio::sync::mpsc::channel(16);
    let (outgoing, mut from_loop) = tokio::sync::mpsc::channel(16);
    let connector = Arc::new(InteractiveConnector {
        connection: Mutex::new(Some(InteractiveConnection { incoming, outgoing })),
    });
    let control = Arc::new(ControlLoop::new(connector, manager.clone(), loop_config()).unwrap());
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    let task = tokio::spawn({
        let control = Arc::clone(&control);
        async move { control.run(shutdown).await }
    });

    to_loop.send(start).await.unwrap();
    let usage_event_seq = loop {
        let msg = from_loop.recv().await.unwrap();
        if let ClientMessage::Event { sequence, envelope } = msg
            && matches!(
                envelope.event,
                gatehouse_wire::HarnessEvent::UsageObserved { .. }
            )
        {
            break sequence;
        }
    };
    assert_eq!(
        manager
            .usage_records(actor, session_id)
            .await
            .unwrap()
            .len(),
        1
    );

    to_loop
        .send(ServerMessage::AcknowledgeEvents {
            through_sequence: usage_event_seq,
        })
        .await
        .unwrap();
    to_loop.send(ServerMessage::Drain).await.unwrap();
    task.await.unwrap().unwrap();

    assert_eq!(
        manager
            .usage_records(actor, session_id)
            .await
            .unwrap()
            .len(),
        0
    );
}

struct CheckingConnector {
    manager: Arc<SessionManager>,
    pending_at_connect: Arc<Mutex<Option<usize>>>,
}

#[async_trait]
impl ControlConnector for CheckingConnector {
    async fn connect(
        &self,
        _hello: ClientMessage,
    ) -> Result<Box<dyn ControlConnection>, ControlError> {
        let pending = self.manager.pending_reconciliation_count().await;
        *self.pending_at_connect.lock().unwrap() = Some(pending);
        Ok(Box::new(MockConnection {
            messages: VecDeque::from([ServerMessage::Drain]),
            sent: Arc::new(Mutex::new(Vec::new())),
        }))
    }
}

fn make_reconcile_manager(
    workspace: &std::path::Path,
    sessions_root: &std::path::Path,
    profile: ProfileId,
) -> SessionManager {
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    SessionManager::new(
        replay_policy(workspace, profile),
        drivers,
        backends,
        sessions_root,
    )
    .unwrap()
}

#[tokio::test]
async fn control_loop_reconciles_persisted_sessions_before_connecting() {
    let temporary = tempfile::TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let sessions_root = temporary.path().join("sessions");
    let profile = ProfileId::new();
    let actor = ActorId::new();
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor,
            profile_id: profile,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: [
                SessionAction::Start,
                SessionAction::Observe,
                SessionAction::Terminate,
            ]
            .into_iter()
            .collect(),
        },
    };
    let leaked_session_id = envelope.request.session_id;

    // Start a session and drop the manager without stopping to simulate a crash.
    {
        let manager = make_reconcile_manager(&workspace, &sessions_root, profile);
        manager.start(envelope.clone()).await.unwrap();
    }

    // Restarted manager sees the leaked session pending reconciliation.
    let restarted = Arc::new(make_reconcile_manager(&workspace, &sessions_root, profile));
    assert_eq!(restarted.pending_reconciliation_count().await, 1);

    let pending_at_connect = Arc::new(Mutex::new(None));
    let connector = Arc::new(CheckingConnector {
        manager: Arc::clone(&restarted),
        pending_at_connect: Arc::clone(&pending_at_connect),
    });
    let control = ControlLoop::new(
        connector,
        Arc::clone(&restarted),
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: Some(BackendKind::Local),
                runtime_report: None,
                workspace_git_origins: vec![],
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: std::collections::BTreeMap::new(),
                orchestrator_id: "orch-reconcile".into(),
                version: "0.2.0".into(),
                capabilities: BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 2,
            },
            heartbeat_interval: Duration::from_secs(10),
            reconnect_delay: Duration::from_millis(20),
            max_pending_events: 16,
            max_pending_bytes: 64 * 1024,
        },
    )
    .unwrap();
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    control.run(shutdown).await.unwrap();

    assert_eq!(*pending_at_connect.lock().unwrap(), Some(0));
    assert_eq!(restarted.pending_reconciliation_count().await, 0);
    drop(control);
    drop(restarted);

    // A fresh manager started afterwards sees the reconciled session ID as retired.
    let fresh = make_reconcile_manager(&workspace, &sessions_root, profile);
    assert_eq!(fresh.pending_reconciliation_count().await, 0);
    let mut reuse = envelope;
    reuse.request.session_id = leaked_session_id;
    reuse.idempotency_key = CommandId::new();
    assert!(matches!(
        fresh.start(reuse).await,
        Err(orch_core::CoreError::Conflict("session ID already exists"))
    ));
}

#[test]
fn start_message_validates_remote_assets_and_binds_fingerprint() {
    use gatehouse_wire::{
        AssetKind, AssetPlacement, CredentialLease, CredentialPurpose, EnsureValid,
        RemoteAssetBlobQuery, RemoteAssetDescriptor,
    };
    let actor = ActorId::new();
    let session = SessionId::new();
    let profile = ProfileId::new();
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: session,
            owner_id: actor,
            profile_id: profile,
            harness: HarnessKind::Claude,
            workspace: "/workspace".into(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: vec![],
            allowed_actions: [SessionAction::Start].into(),
        },
    };
    let valid_lease = CredentialLease {
        credential_id: "asset-cred".into(),
        version: 1,
        actor_id: actor,
        session_id: session,
        orchestrator_id: "orch-1".into(),
        profile_id: profile,
        harness: HarnessKind::Claude,
        environment_name: "ASSET_AUTH".into(),
        purpose: CredentialPurpose::AssetFetch,
        recipient: "org-skill".into(),
        expires_at_unix_seconds: 9999,
    };
    let valid_descriptor = RemoteAssetDescriptor {
        kind: AssetKind::Skill,
        placement: AssetPlacement::Harness,
        target: "org-skill/SKILL.md".into(),
        sha256: "a".repeat(64),
        size_bytes: 128,
        source_id: "org-skill".into(),
        revision: "v1".into(),
        locator: "SKILL.md".into(),
        is_approved: false,
        credential: Some(valid_lease.clone()),
    };
    let make_start = |remote_assets| ServerMessage::Start {
        traceparent: None,
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        envelope: Box::new(envelope.clone()),
        workspace_from: None,
        workspace: None,
        credentials: vec![],
        remote_assets,
        network: None,
        agent_tools: None,
        external_mcp_servers: Vec::new(),
    };
    let msg_a = make_start(vec![valid_descriptor.clone()]);
    assert!(msg_a.ensure_valid().is_ok());

    let mut changed_digest = valid_descriptor.clone();
    changed_digest.sha256 = "b".repeat(64);
    let msg_b = make_start(vec![changed_digest]);
    assert_ne!(
        super::fingerprint::assignment_fingerprint(&msg_a).unwrap(),
        super::fingerprint::assignment_fingerprint(&msg_b).unwrap()
    );

    // Unapproved plugin rejected.
    let mut unapproved_plugin = valid_descriptor.clone();
    unapproved_plugin.kind = AssetKind::Plugin;
    unapproved_plugin.placement = AssetPlacement::Home;
    unapproved_plugin.is_approved = false;
    assert!(make_start(vec![unapproved_plugin]).ensure_valid().is_err());

    // Mismatched lease recipient rejected.
    let mut bad_lease = valid_descriptor;
    let mut wrong_lease = valid_lease;
    wrong_lease.recipient = "other-source".into();
    bad_lease.credential = Some(wrong_lease);
    assert!(make_start(vec![bad_lease]).ensure_valid().is_err());

    // RemoteAssetBlobQuery validation.
    let query = RemoteAssetBlobQuery {
        session_id: session,
        source_id: "org-skill".into(),
        revision: "v1".into(),
        locator: "SKILL.md".into(),
        sha256: "a".repeat(64),
    };
    assert!(query.ensure_valid().is_ok());
    let mut bad_query = query;
    bad_query.locator = "../escape".into();
    assert!(bad_query.ensure_valid().is_err());
}

#[test]
fn start_message_network_validation_enforces_policy_matching() {
    let dir = tempfile::tempdir().unwrap();
    let mut start = usage_start_message(
        ActorId::new(),
        SessionId::new(),
        ProfileId::new(),
        dir.path(),
    );
    start.ensure_valid().unwrap();

    // Non-policy session must reject unexpected network config.
    if let ServerMessage::Start { network, .. } = &mut start {
        *network = Some(Box::new(gatehouse_wire::SessionNetworkConfig {
            policy: gatehouse_wire::NetworkPolicy {
                id: "egress".into(),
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
            },
            policy_label: None,
            grants: vec![],
            prompt_timeout_seconds: None,
            placement: gatehouse_wire::EgressPlacement::Auto,
            gatehouse_session_ca_pem: None,
            egress_bindings: vec![],
        }));
    }
    assert!(start.ensure_valid().is_err());

    // Policy session with matching id/revision passes; missing or mismatched fails.
    if let ServerMessage::Start { envelope, .. } = &mut start {
        envelope.request.options.runtime.network = gatehouse_wire::NetworkAccess::Policy {
            id: "egress".into(),
            revision: 1,
        };
    }
    start.ensure_valid().unwrap();

    if let ServerMessage::Start { network, .. } = &mut start {
        network.as_mut().unwrap().policy.revision = 2;
    }
    assert!(start.ensure_valid().is_err());

    if let ServerMessage::Start { network, .. } = &mut start {
        *network = None;
    }
    assert!(start.ensure_valid().is_err());
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn start_assignment_replay_does_not_re_redeem_agent_tool_grant() {
    use crate::{AgentToolBroker, AgentToolsControlConfig};
    use gatehouse_wire::{
        AgentToolKind, AgentToolRpcRequest, AgentToolRpcResponse, AgentToolsLaunchGrant, RequestId,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingBroker {
        redeems: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl AgentToolBroker for CountingBroker {
        async fn redeem(
            &self,
            _grant_id: RequestId,
        ) -> Result<(orch_runtime::SecretString, u64), ControlError> {
            let count = self.redeems.fetch_add(1, Ordering::SeqCst);
            if count > 0 {
                return Err(ControlError::Unauthorized);
            }
            Ok((
                orch_runtime::SecretString::new("a".repeat(64)),
                4_102_444_800,
            ))
        }
        async fn refresh(
            &self,
            _session_id: SessionId,
        ) -> Result<(orch_runtime::SecretString, u64), ControlError> {
            Ok((
                orch_runtime::SecretString::new("b".repeat(64)),
                4_102_444_800,
            ))
        }
        async fn rpc(
            &self,
            _token: &orch_runtime::SecretString,
            _request: &AgentToolRpcRequest,
        ) -> Result<AgentToolRpcResponse, ControlError> {
            Ok(AgentToolRpcResponse::Tools {
                tools: vec![AgentToolKind::ListSessions],
            })
        }
    }

    let root = tempfile::tempdir().unwrap();
    let workspace = root.path().join("workspace");
    let sessions_root = root.path().join("sessions");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let actor = ActorId::new();
    let manager = Arc::new(make_reconcile_manager(&workspace, &sessions_root, profile));
    let redeems = Arc::new(AtomicUsize::new(0));
    let connector = Arc::new(MockConnector {
        streams: Mutex::new(VecDeque::new()),
        sent: Arc::new(Mutex::new(Vec::new())),
    });
    let control = ControlLoop::new(connector, Arc::clone(&manager), loop_config())
        .unwrap()
        .with_agent_tool_broker(Arc::new(CountingBroker {
            redeems: Arc::clone(&redeems),
        }))
        .with_agent_tools_config(AgentToolsControlConfig::default());
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: SessionId::new(),
            owner_id: actor,
            profile_id: profile,
            harness: HarnessKind::Codex,
            workspace: workspace.to_string_lossy().into_owned(),
            execution: ExecutionTarget::Local {
                identity: SessionIdentity::Daemon,
            },
            options: HarnessOptions::default(),
            assets: Vec::new(),
            allowed_actions: [SessionAction::Start, SessionAction::Terminate]
                .into_iter()
                .collect(),
        },
    };
    let grant = AgentToolsLaunchGrant {
        enabled: true,
        allowed_tools: BTreeSet::from([AgentToolKind::ListSessions]),
        token_grant_id: RequestId::new(),
        expires_at_unix_seconds: 4_102_444_800,
    };
    let assignment = ServerMessage::Start {
        traceparent: None,
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        envelope: Box::new(envelope),
        workspace_from: None,
        credentials: Vec::new(),
        remote_assets: Vec::new(),
        workspace: None,
        network: None,
        agent_tools: Some(grant),
        external_mcp_servers: Vec::new(),
    };
    let (events, _) = tokio::sync::mpsc::channel(16);
    let (egress_tx, _) = tokio::sync::mpsc::channel(16);
    let mut tasks = tokio::task::JoinSet::new();

    // First delivery redeems the one-time grant and starts the session.
    let mut state1 = ReplayState::default();
    let first = control
        .dispatch(
            assignment.clone(),
            &events,
            &egress_tx,
            &mut tasks,
            &mut state1,
        )
        .await
        .unwrap();
    assert!(matches!(
        first,
        ClientMessage::AssignmentResult {
            is_success: true,
            ..
        }
    ));
    assert_eq!(redeems.load(Ordering::SeqCst), 1);

    // Simulated reconnect before ack (fresh ReplayState) redelivers Start -> replays without redeeming!
    let mut state2 = ReplayState::default();
    let replay = control
        .dispatch(assignment, &events, &egress_tx, &mut tasks, &mut state2)
        .await
        .unwrap();
    assert!(matches!(
        replay,
        ClientMessage::AssignmentResult {
            is_success: true,
            ..
        }
    ));
    assert_eq!(redeems.load(Ordering::SeqCst), 1);
    drop(control);
    drop(manager);
}

#[tokio::test]
async fn tunnel_streams_dispatch_never_blocks_on_full_output_and_enforces_cap() {
    use gatehouse_wire::{
        RequestId, ServiceProtocol, TunnelOperation, TunnelRequest, TunnelTarget,
    };

    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let sessions_root = dir.path().join("sessions");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let manager = Arc::new(make_reconcile_manager(&workspace, &sessions_root, profile));
    let mut tunnels = super::tunnel::TunnelStreams::default();
    let (output, _rx) = tokio::sync::mpsc::channel(1);
    // Pre-fill the single-slot output channel with no receiver draining it.
    output
        .try_send(gatehouse_wire::TunnelEvent {
            stream_id: RequestId::new(),
            session_id: SessionId::new(),
            operation: TunnelOperation::Opened,
        })
        .unwrap();

    let conn_id = RequestId::new();
    let actor = ActorId::new();
    let session = SessionId::new();
    let unknown_data = TunnelRequest {
        stream_id: RequestId::new(),
        session_id: session,
        actor_id: actor,
        operation: TunnelOperation::Data { bytes: vec![1, 2] },
    };
    tokio::time::timeout(
        Duration::from_secs(1),
        tunnels.dispatch(
            "orch-test",
            conn_id,
            Arc::clone(&manager),
            unknown_data,
            output.clone(),
        ),
    )
    .await
    .expect("dispatch on unknown stream must not deadlock when output is full");

    for _ in 0..130 {
        let open = TunnelRequest {
            stream_id: RequestId::new(),
            session_id: session,
            actor_id: actor,
            operation: TunnelOperation::Open {
                grant_id: RequestId::new(),
                target: TunnelTarget::SessionLoopback {
                    port: 3000,
                    protocol: ServiceProtocol::Http,
                },
                expires_at_unix_ms: 4_102_444_800_000,
            },
        };
        tokio::time::timeout(
            Duration::from_secs(1),
            tunnels.dispatch(
                "orch-test",
                conn_id,
                Arc::clone(&manager),
                open,
                output.clone(),
            ),
        )
        .await
        .expect("dispatch on capacity overflow must not deadlock when output is full");
    }
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn start_assignment_fails_closed_when_external_mcp_has_leases_without_credential_broker() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let actor = ActorId::new();
    let session = SessionId::new();
    let mut drivers = DriverRegistry::new();
    let driver = Arc::new(StubDriver::new(HarnessKind::Claude));
    drivers.register(driver.clone()).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let policy = PolicyBuilder::new([workspace.clone()])
        .unwrap()
        .allowed_harnesses([HarnessKind::Claude])
        .allowed_profiles([profile])
        .allowed_backends([BackendKind::Local])
        .allowed_actions([SessionAction::Start, SessionAction::Terminate])
        .build()
        .unwrap();
    let manager =
        Arc::new(SessionManager::new(policy, drivers, backends, dir.path().join("homes")).unwrap());
    let connector = Arc::new(MockConnector {
        streams: Mutex::new(VecDeque::new()),
        sent: Arc::new(Mutex::new(Vec::new())),
    });
    let control = ControlLoop::new(connector, Arc::clone(&manager), loop_config()).unwrap();
    let envelope = StartSessionEnvelope {
        actor_id: actor,
        idempotency_key: CommandId::new(),
        request: StartSessionRequest {
            session_id: session,
            owner_id: actor,
            profile_id: profile,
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
    let desc = gatehouse_wire::ExternalMcpLaunchDescriptor {
        id: "git-mcp".into(),
        transport: gatehouse_wire::ExternalMcpTransport::Stdio {
            command: "/usr/local/bin/git-mcp".into(),
            args: Vec::new(),
        },
        env_leases: vec![gatehouse_wire::ExternalMcpEnvLease {
            env_name: "GITHUB_TOKEN".into(),
            lease: gatehouse_wire::CredentialLease {
                credential_id: "cred_gh".into(),
                version: 1,
                actor_id: actor,
                session_id: session,
                orchestrator_id: "orch-1".into(),
                profile_id: profile,
                harness: HarnessKind::Claude,
                environment_name: "GITHUB_TOKEN".into(),
                purpose: gatehouse_wire::CredentialPurpose::McpServer,
                recipient: "mcp:git-mcp".into(),
                expires_at_unix_seconds: u64::MAX,
            },
        }],
        header_leases: Vec::new(),
        allowed_tools: Vec::new(),
        denied_tools: Vec::new(),
        timeout_seconds: 30,
    };
    let assignment = ServerMessage::Start {
        traceparent: None,
        sequence: 1,
        expires_at_unix_seconds: u64::MAX,
        envelope: Box::new(envelope),
        workspace_from: None,
        workspace: None,
        credentials: Vec::new(),
        remote_assets: Vec::new(),
        network: None,
        agent_tools: None,
        external_mcp_servers: vec![desc],
    };
    assert!(assignment.ensure_valid().is_ok());
    let (events, _) = tokio::sync::mpsc::channel(16);
    let (egress_tx, _) = tokio::sync::mpsc::channel(16);
    let mut tasks = tokio::task::JoinSet::new();
    let mut state = ReplayState::default();
    let outcome = control
        .dispatch(assignment, &events, &egress_tx, &mut tasks, &mut state)
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        ClientMessage::AssignmentResult {
            is_success: false,
            failure: Some(crate::AssignmentFailure::CredentialAccess),
            ..
        }
    ));
}

#[tokio::test]
async fn control_loop_handles_egress_revocation_and_network_delta_messages() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("workspace");
    let sessions_root = dir.path().join("sessions");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let session = SessionId::new();
    let manager = Arc::new(make_reconcile_manager(&workspace, &sessions_root, profile));
    let sent = Arc::new(Mutex::new(Vec::new()));
    let delta_rule = gatehouse_wire::EgressRule {
        id: "live-allow".into(),
        label: "Live rule".into(),
        enabled: true,
        matcher: gatehouse_wire::EgressMatch {
            destination: gatehouse_wire::DestinationPattern::Host {
                name: "api.example.com".into(),
            },
            protocol: gatehouse_wire::ServiceProtocol::Https,
            ports: vec![443],
            methods: vec![gatehouse_wire::HttpMethod::Get],
            paths: Vec::new(),
            git_ssh: None,
        },
        action: gatehouse_wire::EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    };
    let connector = Arc::new(MockConnector {
        streams: Mutex::new(VecDeque::from([VecDeque::from([
            ServerMessage::RevokeSessionCredentials {
                session_id: session,
                credential_ids: vec!["cred-1".into()],
            },
            ServerMessage::SessionNetworkDelta {
                session_id: session,
                rule: delta_rule,
            },
            ServerMessage::Drain,
        ])])),
        sent: Arc::clone(&sent),
    });
    let control = ControlLoop::new(connector, manager, loop_config()).unwrap();
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    control.run(shutdown).await.unwrap();
}

/// A request's trace rides the queued assignment and the gateway's frame into the
/// orchestrator's unit, and leaves again on the orchestrator's calls to the gateway.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn traceparent_survives_server_to_orchestrator_to_gateway() {
    use tonic::service::Interceptor as _;
    const PARENT: &str = "00-0123456789abcdef0123456789abcdef-0123456789abcdef-01";
    const TRACE: &str = "0123456789abcdef0123456789abcdef";
    let (_root, control, request) = filesystem_fixture(true).await;
    let queued = gatehouse_trace_context::in_remote_context(Some(PARENT), async {
        ServerMessage::Filesystem {
            sequence: 1,
            expires_at_unix_seconds: u64::MAX,
            request,
            traceparent: gatehouse_trace_context::traceparent(),
        }
    })
    .await;
    let relayed: ServerMessage = crate::Frame::message(&queued).unwrap().decode().unwrap();
    relayed.ensure_valid().unwrap();
    let ServerMessage::Filesystem { traceparent, .. } = &relayed else {
        panic!("relayed a different message");
    };
    let carried = traceparent.clone();

    let logs = tempfile::tempdir().unwrap();
    let path = logs.path().join("log");
    let subscriber = gatehouse_logging::subscriber(gatehouse_logging::Config {
        filter: "debug".into(),
        file: Some(path.clone()),
        json: true,
        console: gatehouse_logging::Console::Stderr,
    })
    .unwrap();
    let guard = tracing::subscriber::set_default(subscriber);
    let (events, _) = tokio::sync::mpsc::channel(1);
    let (egress, _) = tokio::sync::mpsc::channel(1);
    let mut tasks = tokio::task::JoinSet::new();
    let mut state = ReplayState {
        spool: control.spool.clone(),
        ..ReplayState::default()
    };
    control
        .dispatch(relayed, &events, &egress, &mut tasks, &mut state)
        .await
        .unwrap();
    drop(guard);
    let unit = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|line| line["span"]["op"] == "session.filesystem")
        .expect("the filesystem unit logged its closing line");
    assert_eq!(unit["span"]["trace_id"], TRACE);

    let outbound = gatehouse_trace_context::in_remote_context(carried.as_deref(), async {
        crate::grpc::Propagate
            .call(tonic::Request::new(()))
            .unwrap()
    })
    .await;
    let sent = outbound
        .metadata()
        .get("traceparent")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(sent.starts_with(&format!("00-{TRACE}-")), "{sent}");
    control.manager.ensure_stopped().await.unwrap();
}
