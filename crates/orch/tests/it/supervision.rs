use std::collections::BTreeSet;
use std::fs;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{
    ActorId, CommandId, ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions,
    ProfileId, SessionAction, SessionId, SessionIdentity, StartSessionEnvelope,
    StartSessionRequest,
};
use orch_core::{BackendRegistry, CoreError, PolicyBuilder, SessionManager};
use orch_driver::{
    DriverError, DriverLaunchContext, DriverRegistry, HarnessDriver, HarnessSession, ProbeReport,
    ProbeRequest,
};
use orch_runtime::{ExecutionBackend, LaunchSpec, RunningProcess, RuntimeReconcileOutcome};
use orch_runtime_local::{LocalBackend, LocalBackendConfig};

struct RealSleepDriver;

struct RealSleepSession {
    session_id: SessionId,
    process: Arc<dyn RunningProcess>,
}

#[async_trait]
impl HarnessDriver for RealSleepDriver {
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
        let mut spec = LaunchSpec::new("/bin/sh", &context.workspace, &context.home);
        spec.arguments = vec!["-c".into(), "exec sleep 30".into()];
        spec.environment
            .insert_plain("PATH", "/usr/bin:/bin")
            .map_err(DriverError::from)?;
        let process = backend.spawn(spec).await?;
        Ok(Arc::new(RealSleepSession {
            session_id: context.session_id,
            process,
        }))
    }
}

#[async_trait]
impl HarnessSession for RealSleepSession {
    fn harness(&self) -> HarnessKind {
        HarnessKind::Codex
    }

    fn session_id(&self) -> SessionId {
        self.session_id
    }

    async fn send(&self, _command: HarnessCommand) -> Result<(), DriverError> {
        Ok(())
    }

    async fn next_event(&self) -> Result<Option<HarnessEvent>, DriverError> {
        Ok(None)
    }

    async fn ensure_terminated(&self) -> Result<(), DriverError> {
        orch_runtime::ensure_process_terminated(self.process.as_ref(), Duration::from_secs(1))
            .await
            .map_err(DriverError::from)
    }
}

fn build_local_manager(
    workspace: &std::path::Path,
    sessions_root: &std::path::Path,
    profile_id: ProfileId,
) -> SessionManager {
    let policy = PolicyBuilder::new([workspace.to_path_buf()])
        .unwrap()
        .allowed_profiles([profile_id])
        .allowed_actions([
            SessionAction::Start,
            SessionAction::Observe,
            SessionAction::Terminate,
        ])
        .daemon_identity(true)
        .root_identity(true)
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers.register(Arc::new(RealSleepDriver)).unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(
            LocalBackend::new(LocalBackendConfig {
                is_current_identity_allowed: true,
                is_root_allowed: true,
                allowed_uids: BTreeSet::new(),
                allowed_gids: BTreeSet::new(),
            })
            .with_reconciliation_grace(Duration::from_millis(500)),
        ))
        .unwrap();
    SessionManager::new(policy, drivers, backends, sessions_root).unwrap()
}

fn start_envelope(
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

#[tokio::test]
async fn restart_recovery_terminates_real_orphaned_local_process_and_retires_session() {
    let temp = tempfile::TempDir::new().unwrap();
    let workspace = temp.path().join("workspace");
    let sessions_root = temp.path().join("sessions");
    fs::create_dir(&workspace).unwrap();
    let profile_id = ProfileId::new();
    let actor_id = ActorId::new();
    let envelope = start_envelope(actor_id, profile_id, &workspace);
    let session_id = envelope.request.session_id;

    // Launch a real local process and drop the manager without stopping to simulate a crash.
    {
        let manager = build_local_manager(&workspace, &sessions_root, profile_id);
        manager.start(envelope.clone()).await.unwrap();
        assert!(sessions_root.join(session_id.to_string()).is_dir());
    }

    // Recreate the manager from the same persisted state directory.
    let restarted = build_local_manager(&workspace, &sessions_root, profile_id);
    assert_eq!(restarted.pending_reconciliation_count().await, 1);

    // New starts are blocked until persisted sessions are reconciled.
    let blocked = start_envelope(actor_id, profile_id, &workspace);
    assert!(matches!(
        restarted.start(blocked.clone()).await,
        Err(CoreError::Conflict(
            "persisted sessions require reconciliation"
        ))
    ));

    // Reconcile persisted sessions: the real orphaned OS process must be terminated.
    let report = restarted.ensure_reconciled().await.unwrap();
    assert_eq!(report.sessions.len(), 1);
    assert_eq!(report.sessions[0].session_id, session_id);
    assert_eq!(report.sessions[0].runtimes.len(), 1);
    assert_eq!(
        report.sessions[0].runtimes[0].outcome,
        RuntimeReconcileOutcome::Terminated
    );
    assert!(!sessions_root.join(session_id.to_string()).exists());

    // Extract the PID from the reconciled process_id and verify it is no longer running.
    let pid: u32 = report.sessions[0].runtimes[0]
        .process_id
        .strip_prefix("local:")
        .unwrap()
        .parse()
        .unwrap();
    let proc_stat = fs::read_to_string(format!("/proc/{pid}/stat"));
    assert!(
        proc_stat.is_err(),
        "orphaned process {pid} should be terminated and reaped"
    );

    // Reconciled session ID cannot be reused, while a fresh session starts cleanly.
    let mut reuse = envelope;
    reuse.idempotency_key = CommandId::new();
    assert!(matches!(
        restarted.start(reuse).await,
        Err(CoreError::Conflict("session ID already exists"))
    ));
    restarted.start(blocked).await.unwrap();
    restarted.ensure_stopped().await.unwrap();
}
