use crate::support::Fixture;
use axum::{
    body::Body,
    http::{Request, StatusCode},
};
use gatehouse_wire::{
    ActorId, FilesystemOperation, FilesystemRequest, FilesystemResponse, HarnessKind, RequestId,
    RuntimeCapability, SessionAction,
};
use http_body_util::BodyExt;
use mochiba_filesystem::FilesystemRequests as _;
use mochiba_sessions::{SessionAdmission as _, SessionPolicy as _};
use orch_control::{ControlLoop, ControlLoopConfig, FilesystemOutcome, Heartbeat};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use orch_runtime::{
    BackendKind, ExecutionBackend, HostIdentity, LaunchSpec, PersistedRuntimeIdentity,
    ProcessInspection, PtySession, PtySpec, RunningProcess, RuntimeError, RuntimeIdentity,
    RuntimeProcessId, RuntimeReconcileOutcome,
};
use orch_testkit::{ScriptedBackend, StubDriver};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use tower::ServiceExt;

/// Local test backend that delegates process launches to `ScriptedBackend` and PTYs to `orch_terminal`.
struct LocalPtyBackend(ScriptedBackend);

#[async_trait::async_trait]
impl ExecutionBackend for LocalPtyBackend {
    fn kind(&self) -> BackendKind {
        self.0.kind()
    }
    fn capabilities(&self) -> BTreeSet<RuntimeCapability> {
        let mut caps = self.0.capabilities();
        caps.insert(RuntimeCapability::Pty);
        caps
    }
    fn ensure_supported(&self, spec: &LaunchSpec) -> Result<(), RuntimeError> {
        self.0.ensure_supported(spec)
    }
    async fn host_identity(
        &self,
        identity: &RuntimeIdentity,
    ) -> Result<Option<HostIdentity>, RuntimeError> {
        self.0.host_identity(identity).await
    }
    async fn spawn(&self, spec: LaunchSpec) -> Result<Arc<dyn RunningProcess>, RuntimeError> {
        self.0.spawn(spec).await
    }
    async fn inspect(&self, id: &RuntimeProcessId) -> Result<ProcessInspection, RuntimeError> {
        self.0.inspect(id).await
    }
    async fn destroy(&self, id: &RuntimeProcessId) -> Result<(), RuntimeError> {
        self.0.destroy(id).await
    }
    async fn spawn_pty(&self, spec: PtySpec) -> Result<Arc<dyn PtySession>, RuntimeError> {
        spec.ensure_valid()?;
        let terminal = orch_terminal::Terminal::open_command(
            &spec.working_directory,
            &spec.home_directory,
            &spec.identity,
            spec.columns,
            spec.rows,
            spec.command.as_deref(),
        )
        .map_err(|error| RuntimeError::io("spawn local pty", error))?;
        Ok(Arc::new(terminal))
    }
    async fn reconcile_runtime(
        &self,
        process_id: &RuntimeProcessId,
        identity: &PersistedRuntimeIdentity,
    ) -> Result<RuntimeReconcileOutcome, RuntimeError> {
        self.0.reconcile_runtime(process_id, identity).await
    }
}

pub(super) struct RunningControl {
    pub(super) stop: tokio::sync::watch::Sender<bool>,
    pub(super) task: Option<tokio::task::JoinHandle<Result<(), orch_control::ControlError>>>,
}
impl Drop for RunningControl {
    fn drop(&mut self) {
        let _ = self.stop.send(true);
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}
pub(super) async fn launch(
    fixture: &Fixture,
    runner_id: &str,
    connector: orch_control::GrpcConnector,
    root: &std::path::Path,
) -> (RunningControl, Arc<SessionManager>) {
    let policy = PolicyBuilder::new([root.join("workspace")])
        .unwrap()
        .allowed_profiles([fixture.profile.id])
        .allowed_actions(fixture.profile.allowed_actions.clone())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(StubDriver::new(HarnessKind::Claude)))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends
        .register(Arc::new(LocalPtyBackend(ScriptedBackend::new(
            BackendKind::Local,
            [],
        ))))
        .unwrap();
    let manager =
        Arc::new(SessionManager::new(policy, drivers, backends, root.join("sessions")).unwrap());
    let control = ControlLoop::new(
        Arc::new(connector),
        manager.clone(),
        ControlLoopConfig {
            heartbeat: Heartbeat {
                runtime_backend: None,
                runtime_report: None,
                workspace_git_origins: Vec::new(),
                is_workspace_git_credentials_available: false,
                is_workspace_git_ssh_known_hosts_available: false,
                supports_staged_git_workspaces: false,
                shared_storage_roots: std::collections::BTreeMap::new(),
                orchestrator_id: runner_id.into(),
                version: "test".into(),
                capabilities: BTreeSet::from([RuntimeCapability::Pty]),
                acp_agents: Vec::new(),
                capacity: 8,
            },
            heartbeat_interval: Duration::from_secs(1),
            reconnect_delay: Duration::from_millis(50),
            max_pending_events: 16,
            max_pending_bytes: 1024 * 1024,
        },
    )
    .unwrap();
    let control = control
        .with_spool(
            root.join("spool"),
            orch_control::SpoolIdentity {
                orchestrator_id: runner_id.into(),
                profile_id: fixture.profile.id,
                endpoint: fixture.endpoint.clone(),
            },
        )
        .unwrap();
    let (stop, receiver) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move { control.run(receiver).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while fixture.machine(runner_id).await.connection_id.is_none() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    (
        RunningControl {
            stop,
            task: Some(task),
        },
        manager,
    )
}
async fn completed(fixture: &Fixture, request: &FilesystemRequest) -> FilesystemOutcome {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let record = fixture
                .server
                .filesystem_result(
                    &fixture.admin,
                    &request.session_id.to_string(),
                    &request.request_id.to_string(),
                )
                .await
                .unwrap();
            if let Some(outcome) = record.outcome {
                return outcome;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn filesystem_http_to_control_loop_creates_reads_and_preserves_request_receipts() {
    let root = tempfile::tempdir_in("/dev/shm").unwrap();
    let workspace = root.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut fixture = Fixture::new().await;
    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture.profile.allowed_actions.extend([
        SessionAction::BrowseFiles,
        SessionAction::CreateFiles,
        SessionAction::WriteFiles,
    ]);
    fixture
        .server
        .put_profile(&fixture.admin, Some(1), fixture.profile.clone())
        .await
        .unwrap();
    let runner = fixture.enroll("files").await;
    let (mut control, manager) =
        launch(&fixture, &runner.id, runner.connector(), root.path()).await;
    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    let session_id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    let request = FilesystemRequest {
        request_id: RequestId::new(),
        actor_id: fixture.admin.actor_id,
        session_id,
        root_id: "workspace".into(),
        path: "created.txt".into(),
        operation: FilesystemOperation::Create {
            bytes: b"hello".to_vec(),
        },
    };
    let record = submit_http(&fixture, &request).await;
    let created = completed(&fixture, &request).await;
    assert!(
        matches!(
            created,
            FilesystemOutcome::Success {
                response: FilesystemResponse::Created { .. }
            }
        ),
        "{created:?}; session {}",
        fixture
            .server
            .session(&fixture.admin, &session_id.to_string())
            .await
            .unwrap()
            .value
            .status
    );
    std::fs::write(workspace.join("created.txt"), "changed by agent").unwrap();
    let replay = fixture
        .server
        .request_filesystem(&fixture.admin, request.clone())
        .await
        .unwrap();
    assert_eq!(replay.sequence, record.sequence);
    assert_eq!(
        std::fs::read_to_string(workspace.join("created.txt")).unwrap(),
        "changed by agent"
    );
    let mut changed = request.clone();
    changed.operation = FilesystemOperation::Create {
        bytes: b"different".to_vec(),
    };
    assert!(
        fixture
            .server
            .request_filesystem(&fixture.admin, changed)
            .await
            .is_err()
    );
    let read = FilesystemRequest {
        request_id: RequestId::new(),
        operation: FilesystemOperation::Read {
            offset: 0,
            length: 64,
        },
        ..request.clone()
    };
    fixture
        .server
        .request_filesystem(&fixture.admin, read.clone())
        .await
        .unwrap();
    assert!(
        matches!(completed(&fixture,&read).await,FilesystemOutcome::Success{response:FilesystemResponse::Read{bytes,..}} if bytes==b"changed by agent")
    );
    ensure_git_requires_terminal(&fixture, &manager, &read).await;
    editor::exercise(&fixture, &read).await;
    ensure_denials(&fixture, &manager, &read).await;
    control.stop.send(true).unwrap();
    control.task.take().unwrap().await.unwrap().unwrap();
    assert_eq!(manager.session_count().await, 0);
}

async fn submit_http(
    fixture: &Fixture,
    request: &FilesystemRequest,
) -> mochiba_filesystem::FilesystemRecord {
    let session_id = request.session_id;
    let app = mochiba_router::router(fixture.server.clone());
    let uri = format!("/api/v1/sessions/{session_id}/filesystem");
    let post = |token: bool| {
        let mut builder = Request::builder()
            .method("POST")
            .uri(&uri)
            .header("content-type", "application/json");
        if token {
            builder = builder.header("authorization", format!("Bearer {}", "b".repeat(64)));
        }
        builder
            .body(Body::from(serde_json::to_vec(request).unwrap()))
            .unwrap()
    };
    assert_eq!(
        app.clone().oneshot(post(false)).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let response = app.oneshot(post(true)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let record: mochiba_filesystem::FilesystemRecord =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(record.request.request_id, request.request_id);
    record
}

async fn ensure_denials(fixture: &Fixture, manager: &SessionManager, read: &FilesystemRequest) {
    let session_id = read.session_id;
    let unauthorized = FilesystemRequest {
        actor_id: ActorId::new(),
        request_id: RequestId::new(),
        ..read.clone()
    };
    assert!(
        fixture
            .server
            .request_filesystem(&fixture.admin, unauthorized.clone())
            .await
            .is_err()
    );
    assert!(manager.filesystem(unauthorized).await.is_err());
    let mut limited = fixture.profile.clone();
    limited.allowed_actions.remove(&SessionAction::BrowseFiles);
    fixture
        .server
        .put_profile(&fixture.admin, Some(3), limited)
        .await
        .unwrap();
    assert!(
        fixture
            .server
            .filesystem_result(
                &fixture.admin,
                &session_id.to_string(),
                &read.request_id.to_string()
            )
            .await
            .is_err()
    );
}

#[path = "state.rs"]
mod state;

#[path = "editor.rs"]
mod editor;

#[path = "mutations.rs"]
mod mutations;

async fn ensure_git_requires_terminal(
    fixture: &Fixture,
    manager: &SessionManager,
    read: &FilesystemRequest,
) {
    let git = FilesystemRequest {
        request_id: RequestId::new(),
        path: String::new(),
        operation: FilesystemOperation::Changes,
        ..read.clone()
    };
    assert!(matches!(
        fixture
            .server
            .request_filesystem(&fixture.admin, git.clone())
            .await,
        Err(mochiba_state::ServerError::Forbidden)
    ));
    assert!(manager.filesystem(git).await.is_err());
}
