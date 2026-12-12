use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{
    ActorId, CommandEnvelope, CommandId, ExecutionTarget, HarnessCommand, HarnessKind,
    HarnessOptions, ProfileId, SessionAction, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest,
};
use orch_driver::{
    DriverError, DriverLaunchContext, DriverRegistry, HarnessDriver, HarnessSession, ProbeReport,
    ProbeRequest,
};
use orch_runtime::{BackendKind, ExecutionBackend, LaunchSpec, PersistedRuntimeIdentity};
use orch_testkit::{ProcessScript, ScriptedBackend, StubDriver, StubSession};

use super::model::{
    ActiveSessionPhase, PersistedActiveSession, PersistedRuntimeRecord, PersistedStartReceipt,
    RetentionPolicy, SupervisionConfig, SupervisionSnapshot, SupervisionStorage,
};
use super::store::SupervisionLedger;
use crate::{BackendRegistry, CoreError, PolicyBuilder, SessionManager};

fn make_policy(workspace: &std::path::Path, profile_id: ProfileId) -> crate::OrchestratorPolicy {
    PolicyBuilder::new([workspace.to_path_buf()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::Terminate,
        ])
        .max_sessions(4)
        .build()
        .unwrap()
}

fn make_start(
    actor_id: ActorId,
    profile_id: ProfileId,
    workspace: &std::path::Path,
) -> StartSessionEnvelope {
    StartSessionEnvelope {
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
                SessionAction::Terminate,
            ]),
        },
    }
}

#[test]
fn ledger_persists_atomically_enforces_lock_and_rejects_invalid_state() {
    let temp = tempfile::TempDir::new().unwrap();
    let path = temp.path().join("state/supervision.json");
    let storage = SupervisionStorage::File(path.clone());
    let (ledger, loaded) =
        SupervisionLedger::open(&storage, &path, RetentionPolicy::default()).unwrap();
    assert!(loaded.active_sessions.is_empty());

    // A second handle on the same ledger file must fail lock acquisition.
    assert!(matches!(
        SupervisionLedger::open(&storage, &path, RetentionPolicy::default()),
        Err(CoreError::Conflict(_))
    ));

    let session_id = SessionId::new();
    let key = CommandId::new();
    let mut snapshot = SupervisionSnapshot::default();
    snapshot.active_sessions.insert(
        session_id,
        PersistedActiveSession {
            session_id,
            harness: HarnessKind::Codex,
            backend: BackendKind::Local,
            phase: ActiveSessionPhase::Running,
            started_at_unix_seconds: 1_000,
            runtimes: vec![PersistedRuntimeRecord {
                process_id: "local:4242".into(),
                identity: PersistedRuntimeIdentity::Local {
                    pid: 4242,
                    pgid: 4242,
                    start_time_ticks: Some(99),
                },
                launched_at_unix_seconds: 1_000,
            }],
        },
    );
    snapshot.start_receipts.insert(
        key,
        PersistedStartReceipt {
            session_id,
            fingerprint: [7_u8; 32],
            recorded_at_unix_seconds: 1_000,
        },
    );
    ledger.save(&mut snapshot, 1_000).unwrap();
    drop(ledger);

    let (_reopened, reloaded) =
        SupervisionLedger::open(&storage, &path, RetentionPolicy::default()).unwrap();
    assert_eq!(reloaded, snapshot);
}

#[test]
fn retention_bounds_tombstones_and_receipts_without_weakening_protection() {
    let policy = RetentionPolicy {
        max_start_receipts: 3,
        max_retired_sessions: 3,
        start_receipt_ttl_seconds: 60,
        retired_session_ttl_seconds: 60,
    };
    let mut snapshot = SupervisionSnapshot::default();

    // Keep one active session whose receipt is older than TTL; it must never be evicted.
    let active_session = SessionId::new();
    let active_key = CommandId::new();
    snapshot.active_sessions.insert(
        active_session,
        PersistedActiveSession {
            session_id: active_session,
            harness: HarnessKind::Codex,
            backend: BackendKind::Local,
            phase: ActiveSessionPhase::Running,
            started_at_unix_seconds: 100,
            runtimes: Vec::new(),
        },
    );
    snapshot.start_receipts.insert(
        active_key,
        PersistedStartReceipt {
            session_id: active_session,
            fingerprint: [1_u8; 32],
            recorded_at_unix_seconds: 100,
        },
    );

    let mut retired_ids = Vec::new();
    let mut retired_keys = Vec::new();
    for step in 0..8_u64 {
        std::thread::sleep(Duration::from_millis(2));
        let session_id = SessionId::new();
        let key = CommandId::new();
        retired_ids.push(session_id);
        retired_keys.push(key);
        snapshot.retired_sessions.insert(session_id, 100 + step);
        snapshot.start_receipts.insert(
            key,
            PersistedStartReceipt {
                session_id,
                fingerprint: [2_u8; 32],
                recorded_at_unix_seconds: 100 + step,
            },
        );
    }

    // Prune at now = 110 (within TTL, cap should bound both maps).
    snapshot.prune(&policy, 110);
    assert_eq!(snapshot.retired_sessions.len(), 3);
    assert_eq!(snapshot.start_receipts.len(), 3);
    assert!(snapshot.start_receipts.contains_key(&active_key));
    for id in &retired_ids {
        assert!(snapshot.is_session_retired(*id));
    }
    for key in &retired_keys[..6] {
        assert!(snapshot.is_start_key_below_floor(*key));
    }

    // Prune at now = 200 (past TTL: all inactive receipts & tombstones expire, active stays).
    snapshot.prune(&policy, 200);
    assert!(snapshot.retired_sessions.is_empty());
    assert_eq!(snapshot.start_receipts.len(), 1);
    assert!(snapshot.start_receipts.contains_key(&active_key));
    for id in &retired_ids {
        assert!(snapshot.is_session_retired(*id));
    }
    for key in &retired_keys {
        assert!(snapshot.is_start_key_below_floor(*key));
    }
}

#[test]
fn in_memory_storage_creates_no_supervision_file() {
    let temp = tempfile::TempDir::new().unwrap();
    let default_path = temp.path().join("supervision.json");
    let (ledger, mut snapshot) = SupervisionLedger::open(
        &SupervisionStorage::InMemory,
        &default_path,
        RetentionPolicy::default(),
    )
    .unwrap();
    snapshot.retired_sessions.insert(SessionId::new(), 100);
    ledger.save(&mut snapshot, 100).unwrap();
    assert!(!default_path.exists());
}

#[tokio::test]
async fn retired_session_id_and_receipt_survive_manager_restart() {
    let temp = tempfile::TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let sessions_root = temp.path().join("sessions");
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let start = make_start(actor_id, profile_id, &workspace);
    let session_id = start.request.session_id;

    {
        let mut drivers = DriverRegistry::new();
        drivers
            .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
            .unwrap();
        let mut backends = BackendRegistry::new();
        backends
            .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
            .unwrap();
        let manager = SessionManager::new(
            make_policy(&workspace, profile_id),
            drivers,
            backends,
            &sessions_root,
        )
        .unwrap();
        manager.start(start.clone()).await.unwrap();
        manager
            .send_command(CommandEnvelope {
                command_id: CommandId::new(),
                session_id,
                actor_id,
                command: HarnessCommand::Terminate,
            })
            .await
            .unwrap();
    }

    // Recreate SessionManager from persisted state directory.
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let restarted = SessionManager::new(
        make_policy(&workspace, profile_id),
        drivers,
        backends,
        &sessions_root,
    )
    .unwrap();
    assert_eq!(restarted.pending_reconciliation_count().await, 0);

    // Reusing the retired session ID with a fresh idempotency key is rejected.
    let mut reuse_session = start.clone();
    reuse_session.idempotency_key = CommandId::new();
    assert!(matches!(
        restarted.start(reuse_session).await,
        Err(CoreError::Conflict("session ID already exists"))
    ));

    // Replaying the original idempotency key sees the persisted receipt and rejects reuse.
    assert!(matches!(
        restarted.start(start.clone()).await,
        Err(CoreError::SessionUnavailable)
    ));
}

#[tokio::test]
async fn bounded_retention_persists_across_restarts_without_allowing_reuse() {
    let temp = tempfile::TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let sessions_root = temp.path().join("sessions");
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let supervision = SupervisionConfig {
        storage: SupervisionStorage::Default,
        retention: RetentionPolicy {
            max_start_receipts: 3,
            max_retired_sessions: 3,
            start_receipt_ttl_seconds: 3_600,
            retired_session_ttl_seconds: 3_600,
        },
    };

    let mut envelopes = Vec::new();
    {
        let mut drivers = DriverRegistry::new();
        drivers
            .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
            .unwrap();
        let mut backends = BackendRegistry::new();
        backends
            .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
            .unwrap();
        let manager = SessionManager::new_with_supervision(
            make_policy(&workspace, profile_id),
            drivers,
            backends,
            &sessions_root,
            &supervision,
        )
        .unwrap();

        for _ in 0..7 {
            tokio::time::sleep(Duration::from_millis(2)).await;
            let envelope = make_start(actor_id, profile_id, &workspace);
            let session_id = envelope.request.session_id;
            manager.start(envelope.clone()).await.unwrap();
            manager
                .send_command(CommandEnvelope {
                    command_id: CommandId::new(),
                    session_id,
                    actor_id,
                    command: HarnessCommand::Terminate,
                })
                .await
                .unwrap();
            envelopes.push(envelope);
        }
    }

    // Verify on-disk snapshot stayed bounded by max_retired_sessions / max_start_receipts.
    let raw = fs::read(sessions_root.join(".control/supervision.json")).unwrap();
    let on_disk: SupervisionSnapshot = serde_json::from_slice(&raw).unwrap();
    assert!(on_disk.retired_sessions.len() <= 3);
    assert!(on_disk.start_receipts.len() <= 3);
    assert!(on_disk.retired_session_floor.is_some());
    assert!(on_disk.start_receipt_floor.is_some());

    // Restart manager and confirm the oldest (evicted) session ID and key are still rejected.
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Codex)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(ScriptedBackend::new(BackendKind::Local, [])))
        .unwrap();
    let restarted = SessionManager::new_with_supervision(
        make_policy(&workspace, profile_id),
        drivers,
        backends,
        &sessions_root,
        &supervision,
    )
    .unwrap();

    tokio::time::sleep(Duration::from_millis(2)).await;
    let mut reuse_oldest_id = envelopes[0].clone();
    reuse_oldest_id.idempotency_key = CommandId::new();
    assert!(matches!(
        restarted.start(reuse_oldest_id).await,
        Err(CoreError::Conflict("session ID already exists"))
    ));

    let mut reuse_oldest_key = make_start(actor_id, profile_id, &workspace);
    reuse_oldest_key.idempotency_key = envelopes[0].idempotency_key;
    assert!(matches!(
        restarted.start(reuse_oldest_key).await,
        Err(CoreError::Conflict(
            "idempotency key is older than retention floor"
        ))
    ));

    // A fresh session starts cleanly.
    tokio::time::sleep(Duration::from_millis(2)).await;
    let fresh = make_start(actor_id, profile_id, &workspace);
    restarted.start(fresh).await.unwrap();
    restarted.ensure_stopped().await.unwrap();
}

struct SpawnThenFailDriver;

#[async_trait]
impl HarnessDriver for SpawnThenFailDriver {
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
            operation: "test probe",
        })
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        let spec = LaunchSpec::new("fake", &context.workspace, &context.home);
        let _process = backend.spawn(spec).await?;
        // Deliberately fail without destroying the spawned process to test supervisor rollback.
        Err(DriverError::protocol(
            HarnessKind::Codex,
            "simulated handshake failure",
        ))
    }
}

#[tokio::test]
async fn failed_launch_after_spawn_destroys_process_and_rolls_back_ledger() {
    let temp = tempfile::TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let sessions_root = temp.path().join("sessions");
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();

    let mut drivers = DriverRegistry::new();
    drivers.register(Arc::new(SpawnThenFailDriver)).unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let mut backends = BackendRegistry::new();
    backends.register(backend.clone()).unwrap();
    let manager = SessionManager::new(
        make_policy(&workspace, profile_id),
        drivers,
        backends,
        &sessions_root,
    )
    .unwrap();

    let envelope = make_start(actor_id, profile_id, &workspace);
    let session_id = envelope.request.session_id;
    assert!(manager.start(envelope).await.is_err());
    assert_eq!(manager.session_count().await, 0);
    assert!(!sessions_root.join(session_id.to_string()).exists());

    // The process spawned before failure must have been destroyed by SupervisedBackend.
    let pid = orch_runtime::RuntimeProcessId::parse("scripted:1").unwrap();
    assert_eq!(
        backend.inspect(&pid).await.unwrap(),
        orch_runtime::ProcessInspection::Missing
    );

    drop(manager);
    let raw = fs::read(sessions_root.join(".control/supervision.json")).unwrap();
    let on_disk: SupervisionSnapshot = serde_json::from_slice(&raw).unwrap();
    assert!(on_disk.active_sessions.is_empty());
    assert!(on_disk.start_receipts.is_empty());
}

struct SpawnBlockingDriver {
    spawned: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
    session: tokio::sync::Mutex<Option<Arc<StubSession>>>,
}

impl Default for SpawnBlockingDriver {
    fn default() -> Self {
        Self {
            spawned: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(0),
            session: tokio::sync::Mutex::new(None),
        }
    }
}

#[async_trait]
impl HarnessDriver for SpawnBlockingDriver {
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
            operation: "test probe",
        })
    }

    async fn launch(
        &self,
        backend: Arc<dyn ExecutionBackend>,
        context: DriverLaunchContext,
    ) -> Result<Arc<dyn HarnessSession>, DriverError> {
        let spec = LaunchSpec::new("fake", &context.workspace, &context.home);
        let process = backend.spawn(spec).await?;
        self.spawned.add_permits(1);
        self.release
            .acquire()
            .await
            .map_err(|_| DriverError::Closed(HarnessKind::Codex))?
            .forget();
        let session = Arc::new(StubSession::new(context.session_id, HarnessKind::Codex));
        *self.session.lock().await = Some(session.clone());
        let _ = process;
        Ok(session)
    }
}

#[tokio::test]
async fn cancelled_start_persists_runtime_and_cleans_up_on_shutdown() {
    let temp = tempfile::TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    fs::create_dir(&workspace).unwrap();
    let sessions_root = temp.path().join("sessions");
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();

    let driver = Arc::new(SpawnBlockingDriver::default());
    let mut drivers = DriverRegistry::new();
    drivers.register(driver.clone()).unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::default()],
    ));
    let mut backends = BackendRegistry::new();
    backends.register(backend).unwrap();
    let manager = SessionManager::new(
        make_policy(&workspace, profile_id),
        drivers,
        backends,
        &sessions_root,
    )
    .unwrap();

    let envelope = make_start(actor_id, profile_id, &workspace);
    let session_id = envelope.request.session_id;
    let task = tokio::spawn({
        let manager = manager.clone();
        async move { manager.start(envelope).await }
    });
    driver.spawned.acquire().await.unwrap().forget();

    // Runtime identity must already be persisted while launch is still in flight.
    let raw = fs::read(sessions_root.join(".control/supervision.json")).unwrap();
    let in_flight: SupervisionSnapshot = serde_json::from_slice(&raw).unwrap();
    assert_eq!(
        in_flight.active_sessions[&session_id].runtimes.len(),
        1,
        "runtime record should be persisted immediately on spawn"
    );

    // Cancel caller future, then run ensure_stopped.
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let stop = tokio::spawn({
        let manager = manager.clone();
        async move { manager.ensure_stopped().await }
    });
    while !manager.is_stopping().await {
        tokio::task::yield_now().await;
    }
    driver.release.add_permits(1);
    stop.await.unwrap().unwrap();
    assert_eq!(manager.session_count().await, 0);
    assert!(
        driver
            .session
            .lock()
            .await
            .as_ref()
            .unwrap()
            .is_terminated()
    );

    // After clean shutdown, ledger has no active sessions and session_id is retired.
    let raw = fs::read(sessions_root.join(".control/supervision.json")).unwrap();
    let after_stop: SupervisionSnapshot = serde_json::from_slice(&raw).unwrap();
    assert!(after_stop.active_sessions.is_empty());
    assert!(after_stop.is_session_retired(session_id));
}
