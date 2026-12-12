use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::{
    ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions, RuntimeCapability,
    RuntimeConstraints, SessionId, SessionIdentity, TurnId,
};
use orch_driver::{DriverError, DriverLaunchContext, HarnessDriver};
use orch_runtime::{
    BackendKind, ExecutionBackend, LaunchSpec, ProcessInspection, ProcessSignal, RuntimeError,
};

use crate::{ProcessScript, ScriptedBackend, ScriptedFailure, StubDriver};

#[tokio::test]
async fn scripted_backend_records_specs_and_stdin() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["one"])],
    ));
    let process = backend
        .spawn(LaunchSpec::new("fake", "/workspace", "/home/agent"))
        .await
        .unwrap();
    process.write_stdin(b"request\n").await.unwrap();
    assert_eq!(backend.specs().await.len(), 1);
    assert_eq!(
        backend.writes(process.id()).await.unwrap(),
        vec![b"request\n".to_vec()]
    );
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"one\n"
    );
}

#[tokio::test]
async fn scripted_backend_enforces_configured_capabilities_fail_closed() {
    let backend = ScriptedBackend::new(BackendKind::Docker, [ProcessScript::stdout_lines(["ok"])])
        .with_capabilities([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::ResourceLimits,
        ]);
    assert_eq!(
        backend.capabilities(),
        BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::ResourceLimits,
        ])
    );

    let mut unsupported = LaunchSpec::new("agent", "/workspace", "/home/agent");
    unsupported
        .required_capabilities
        .insert(RuntimeCapability::NetworkIsolation);
    assert!(matches!(
        backend.spawn(unsupported).await,
        Err(RuntimeError::Unsupported(_))
    ));
    // A rejected launch must not consume a queued script or record a launch spec.
    assert_eq!(backend.specs().await.len(), 0);

    let mut supported = LaunchSpec::new("agent", "/workspace", "/home/agent");
    supported
        .required_capabilities
        .insert(RuntimeCapability::ProcessExecution);
    let process = backend.spawn(supported).await.unwrap();
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"ok\n"
    );
}

#[tokio::test]
async fn scripted_backend_replays_scripts_deterministically() {
    let backend = ScriptedBackend::replay(
        BackendKind::Local,
        [
            ProcessScript::stdout_lines(["first"]),
            ProcessScript::stdout_lines(["second"]),
        ],
    );
    let mut outputs = Vec::new();
    for _ in 0..3 {
        let process = backend
            .spawn(LaunchSpec::new("agent", "/workspace", "/home/agent"))
            .await
            .unwrap();
        let line = process.read_stdout().await.unwrap().unwrap();
        outputs.push(String::from_utf8(line.to_vec()).unwrap());
    }
    assert_eq!(outputs, vec!["first\n", "second\n", "first\n"]);

    backend.reset_replay().await;
    let restarted = backend
        .spawn(LaunchSpec::new("agent", "/workspace", "/home/agent"))
        .await
        .unwrap();
    assert_eq!(
        restarted.read_stdout().await.unwrap().unwrap().as_ref(),
        b"first\n"
    );
}

#[tokio::test]
async fn scripted_process_supports_deterministic_cancellation_and_inspection() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["ready"]).with_wait_until_signaled()],
    ));
    let process = backend
        .spawn(LaunchSpec::new("agent", "/workspace", "/home/agent"))
        .await
        .unwrap();
    let id = process.id().clone();
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Running
    );

    let waiter = {
        let process = Arc::clone(&process);
        tokio::spawn(async move { process.wait().await })
    };
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());

    process.signal(ProcessSignal::Terminate).await.unwrap();
    let exit = tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert!(!exit.is_success);
    assert_eq!(exit.signal, Some(15));
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Exited(exit)
    );
    assert_eq!(
        backend.signals(&id).await.unwrap(),
        vec![ProcessSignal::Terminate]
    );
    backend.destroy(&id).await.unwrap();
    assert_eq!(
        backend.inspect(&id).await.unwrap(),
        ProcessInspection::Missing
    );
}

#[tokio::test]
async fn scripted_backend_injects_spawn_io_and_signal_failures() {
    let backend = ScriptedBackend::new(
        BackendKind::Local,
        [
            ProcessScript::failing_spawn(ScriptedFailure::Timeout("spawn timeout")),
            ProcessScript::stdout_lines(["partial"])
                .with_stderr_lines(["warning"])
                .with_write_failure(ScriptedFailure::Backend("broken stdin".into()))
                .with_stdout_failure(ScriptedFailure::Backend("stdout truncated".into()))
                .with_stderr_failure(ScriptedFailure::Backend("stderr truncated".into()))
                .with_signal_failure(ScriptedFailure::Unsupported("signal blocked"))
                .with_exit_code(42),
        ],
    );
    assert!(matches!(
        backend
            .spawn(LaunchSpec::new("agent", "/workspace", "/home/agent"))
            .await,
        Err(RuntimeError::Timeout("spawn timeout"))
    ));

    let process = backend
        .spawn(LaunchSpec::new("agent", "/workspace", "/home/agent"))
        .await
        .unwrap();
    assert!(matches!(
        process.write_stdin(b"hi").await,
        Err(RuntimeError::Backend(_))
    ));
    assert_eq!(
        process.read_stdout().await.unwrap().unwrap().as_ref(),
        b"partial\n"
    );
    assert!(matches!(
        process.read_stdout().await,
        Err(RuntimeError::Backend(_))
    ));
    assert_eq!(
        process.read_stderr().await.unwrap().unwrap().as_ref(),
        b"warning\n"
    );
    assert!(matches!(
        process.read_stderr().await,
        Err(RuntimeError::Backend(_))
    ));
    assert!(matches!(
        process.signal(ProcessSignal::Interrupt).await,
        Err(RuntimeError::Unsupported("signal blocked"))
    ));
    let exit = process.wait().await.unwrap();
    assert_eq!(exit.code, Some(42));
    assert!(!exit.is_success);
}

#[tokio::test]
async fn stub_driver_emits_usage_and_rejects_missing_backend_capabilities() {
    let turn_id = TurnId::new();
    let backend = Arc::new(
        ScriptedBackend::new(BackendKind::Local, [])
            .with_capabilities([RuntimeCapability::ProcessExecution]),
    );
    let driver = StubDriver::new(HarnessKind::Claude).with_events([HarnessEvent::TextDelta {
        turn_id,
        text: "hello".to_owned(),
    }]);

    let mut failing_context = DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Claude,
        workspace: PathBuf::from("/workspace"),
        home: PathBuf::from("/home/agent"),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions {
            runtime: RuntimeConstraints {
                required: BTreeSet::from([RuntimeCapability::NetworkIsolation]),
                ..RuntimeConstraints::default()
            },
            ..HarnessOptions::default()
        },
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    assert!(matches!(
        driver
            .launch(backend.clone(), failing_context.clone())
            .await,
        Err(DriverError::Runtime(RuntimeError::Unsupported(_)))
    ));

    failing_context.options.runtime.required =
        BTreeSet::from([RuntimeCapability::ProcessExecution]);
    let session = driver.launch(backend, failing_context).await.unwrap();
    let stub = driver.last_session().await.unwrap();
    stub.push_usage(turn_id, 120, 45).await;

    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TextDelta { text, .. }) if text == "hello"
    ));
    match session.next_event().await.unwrap() {
        Some(HarnessEvent::UsageObserved {
            turn_id: observed_turn,
            observation,
        }) => {
            assert_eq!(observed_turn, turn_id);
            assert_eq!(observation.tokens.input, Some(120));
            assert_eq!(observation.tokens.output, Some(45));
            assert!(observation.is_final);
        }
        other => panic!("expected UsageObserved, got {other:?}"),
    }
    session.send(HarnessCommand::Terminate).await.unwrap();
    assert!(stub.is_terminated());
}
