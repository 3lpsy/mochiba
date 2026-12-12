use super::TerminalContext;
use gatehouse_wire::{ExecutionTarget, NetworkAccess, RuntimeConstraints, SessionIdentity};
#[test]
fn terminal_maps_non_local_targets_to_guest_paths_and_uid_gid() {
    let context = TerminalContext {
        workspace: "/host/workspace".into(),
        execution: ExecutionTarget::Docker {
            image: format!("image@sha256:{}", "a".repeat(64)),
            uid: 1000,
            gid: 1001,
        },
        runtime: RuntimeConstraints {
            network: NetworkAccess::Disabled,
            ..Default::default()
        },
    };
    let (identity, workdir, homedir) = context.pty_target(std::path::Path::new("/host/home"));
    assert_eq!(
        identity,
        orch_runtime::RuntimeIdentity::Unix {
            uid: 1000,
            gid: 1001,
            supplementary_groups: vec![],
        }
    );
    assert_eq!(workdir, std::path::PathBuf::from("/workspace"));
    assert_eq!(homedir, std::path::PathBuf::from("/home/agent"));

    let local = TerminalContext {
        workspace: "/host/workspace".into(),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        runtime: RuntimeConstraints::default(),
    };
    let (identity, workdir, homedir) = local.pty_target(std::path::Path::new("/host/home"));
    assert_eq!(identity, orch_runtime::RuntimeIdentity::Current);
    assert_eq!(workdir, std::path::PathBuf::from("/host/workspace"));
    assert_eq!(homedir, std::path::PathBuf::from("/host/home"));
}

#[tokio::test]
async fn queued_terminal_and_editor_opens_recheck_shutdown_after_their_locks() {
    use crate::{BackendRegistry, CoreError, PolicyBuilder, SessionManager};
    use gatehouse_wire::{
        ActorId, CommandId, HarnessKind, HarnessOptions, ProfileId, RequestId, SessionAction,
        SessionId, StartSessionEnvelope, StartSessionRequest, TerminalOperation, TerminalRequest,
    };
    use orch_driver::DriverRegistry;
    use orch_testkit::StubDriver;
    use std::{collections::BTreeSet, sync::Arc, task::Poll};
    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let actor = ActorId::new();
    let actions = BTreeSet::from([
        SessionAction::Start,
        SessionAction::Terminate,
        SessionAction::Terminal,
        SessionAction::BrowseFiles,
        SessionAction::WriteFiles,
    ]);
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
        .register(Arc::new(orch_testkit::ScriptedBackend::new(
            orch_runtime::BackendKind::Local,
            [orch_testkit::ProcessScript::default()],
        )))
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap();
    let id = SessionId::new();
    manager
        .start(StartSessionEnvelope {
            actor_id: actor,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: id,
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
    let session = manager.running_session(id).await.unwrap();
    let terminal_lock = session.terminals.lock().await;
    let editor_lock = session.editor.lock().await;
    let mut terminal = Box::pin(manager.terminal(TerminalRequest {
        request_id: RequestId::new(),
        terminal_id: RequestId::new(),
        actor_id: actor,
        session_id: id,
        operation: TerminalOperation::Open {
            columns: 80,
            rows: 24,
        },
    }));
    let mut editor = Box::pin(manager.editor_connect(actor, id));
    std::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(terminal.as_mut(), cx).is_pending());
        assert!(std::future::Future::poll(editor.as_mut(), cx).is_pending());
        Poll::Ready(())
    })
    .await;
    session.ensure_stopping();
    drop(terminal_lock);
    drop(editor_lock);
    assert!(matches!(terminal.await, Err(CoreError::SessionUnavailable)));
    assert!(matches!(editor.await, Err(CoreError::SessionUnavailable)));
    manager.ensure_stopped().await.unwrap();
}

#[tokio::test]
async fn local_restricted_network_session_rejects_host_pty_open() {
    use crate::{BackendRegistry, CoreError, PolicyBuilder, SessionManager};
    use gatehouse_wire::{
        ActorId, CommandId, HarnessKind, HarnessOptions, ProfileId, RequestId, SessionAction,
        SessionId, StartSessionEnvelope, StartSessionRequest, TerminalOperation, TerminalRequest,
    };
    use orch_driver::DriverRegistry;
    use orch_testkit::StubDriver;
    use std::{collections::BTreeSet, sync::Arc};

    let temporary = tempfile::tempdir().unwrap();
    let workspace = temporary.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let profile = ProfileId::new();
    let actor = ActorId::new();
    let actions = BTreeSet::from([
        SessionAction::Start,
        SessionAction::Terminate,
        SessionAction::Terminal,
    ]);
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
        .register(Arc::new(orch_testkit::ScriptedBackend::new(
            orch_runtime::BackendKind::Local,
            [orch_testkit::ProcessScript::default()],
        )))
        .unwrap();
    let manager =
        SessionManager::new(policy, drivers, backends, temporary.path().join("sessions")).unwrap();
    let id = SessionId::new();
    let mut options = HarnessOptions::default();
    options.runtime.network = NetworkAccess::Disabled;
    manager
        .start(StartSessionEnvelope {
            actor_id: actor,
            idempotency_key: CommandId::new(),
            request: StartSessionRequest {
                session_id: id,
                owner_id: actor,
                profile_id: profile,
                harness: HarnessKind::Codex,
                workspace: workspace.to_string_lossy().into_owned(),
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                options,
                assets: vec![],
                allowed_actions: actions,
            },
        })
        .await
        .unwrap();

    // A restricted Local session must NEVER open an unrestricted host shell PTY.
    let err = manager
        .terminal(TerminalRequest {
            request_id: RequestId::new(),
            terminal_id: RequestId::new(),
            actor_id: actor,
            session_id: id,
            operation: TerminalOperation::Open {
                columns: 80,
                rows: 24,
            },
        })
        .await
        .err()
        .expect("restricted Local PTY must be rejected");
    assert!(matches!(err, CoreError::Unauthorized(_)));
    manager.ensure_stopped().await.unwrap();
}
