use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::{SessionAdmission as _, SessionEvents as _, SessionPolicy as _};
#[path = "support/native_backend.rs"]
mod native_backend;

use crate::support::Fixture;
use gatehouse_wire::*;
use native_backend::NativeBackend;
use orch_control::{ControlLoop, ControlLoopConfig, Heartbeat, SpoolIdentity};
use orch_core::{BackendRegistry, PolicyBuilder, SessionManager};
use orch_driver::DriverRegistry;
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

#[tokio::test]
async fn mtls_control_loop_routes_native_commands_events_and_durable_usage() {
    tokio::time::timeout(Duration::from_secs(20), journey())
        .await
        .expect("orchestrator journey timed out");
}

async fn journey() {
    let directory = tempfile::tempdir().unwrap();
    let workspace = directory.path().join("workspace");
    std::fs::create_dir(&workspace).unwrap();
    let mut fixture = Fixture::new().await;
    let revision = fixture
        .server
        .store
        .get("profiles", &fixture.profile.id.to_string())
        .await
        .unwrap()
        .unwrap()
        .revision;
    fixture.profile.workspace_roots = vec![workspace.to_string_lossy().into_owned()];
    fixture
        .server
        .put_profile(&fixture.admin, Some(revision), fixture.profile.clone())
        .await
        .unwrap();
    let runner = fixture.enroll("native-fixture").await;
    let backend = Arc::new(NativeBackend::new(native_lines()));
    let manager = manager(
        &fixture,
        &workspace,
        &directory.path().join("sessions"),
        backend.clone(),
    );
    let spool = directory.path().join("spool");
    let controller = ControlLoop::new(
        Arc::new(runner.connector()),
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
                orchestrator_id: runner.id.clone(),
                version: "test".into(),
                capabilities: std::collections::BTreeSet::new(),
                acp_agents: Vec::new(),
                capacity: 8,
            },
            heartbeat_interval: Duration::from_millis(100),
            reconnect_delay: Duration::from_millis(10),
            max_pending_events: 128,
            max_pending_bytes: 1024 * 1024,
        },
    )
    .unwrap()
    .with_spool(
        &spool,
        SpoolIdentity {
            orchestrator_id: runner.id.clone(),
            profile_id: fixture.profile.id,
            endpoint: fixture.endpoint.clone(),
        },
    )
    .unwrap();
    let (shutdown, receiver) = tokio::sync::watch::channel(false);
    let task = tokio::spawn(async move { controller.run(receiver).await });
    let abort = task.abort_handle();
    let _guard = AbortOnDrop(abort);
    while fixture.machine(&runner.id).await.connection_id.is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let mut start = fixture.start();
    start.request.workspace = workspace.to_string_lossy().into_owned();
    let id = start.request.session_id;
    fixture
        .server
        .start_session(&fixture.admin, &runner.id, start)
        .await
        .unwrap();
    wait_events(&fixture, id, |events| {
        events
            .iter()
            .any(|e| matches!(e.event, HarnessEvent::Ready { .. }))
    })
    .await;
    let event_count = exchange_turn(&fixture, id, &backend).await;
    assert_usage_api(&fixture, id).await;
    terminate_and_flush(&fixture, id, &manager, &backend, &spool, event_count).await;
    shutdown.send(true).unwrap();
    task.await.unwrap().unwrap();
}

fn manager(
    fixture: &Fixture,
    workspace: &std::path::Path,
    home: &std::path::Path,
    backend: Arc<NativeBackend>,
) -> Arc<SessionManager> {
    let policy = PolicyBuilder::new([workspace.to_owned()])
        .unwrap()
        .allowed_profiles([fixture.profile.id])
        .allowed_actions(fixture.profile.allowed_actions.clone())
        .build()
        .unwrap();
    let mut drivers = DriverRegistry::new();
    drivers
        .register(Arc::new(orch_claude::ClaudeDriver::default()))
        .unwrap();
    let mut backends = BackendRegistry::new();
    backends.register(backend).unwrap();
    Arc::new(SessionManager::new(policy, drivers, backends, home).unwrap())
}

async fn wait_events(
    fixture: &Fixture,
    id: SessionId,
    ready: impl Fn(&[EventEnvelope]) -> bool,
) -> Vec<EventEnvelope> {
    loop {
        let events = fixture
            .server
            .session_events(&fixture.admin, &id.to_string(), 0)
            .await
            .unwrap();
        if ready(&events) {
            return events;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn native_lines() -> Vec<String> {
    let session = "01900000-0000-7000-8000-000000000001";
    vec![
        json!({"type":"system","subtype":"init","session_id":session,"claude_code_version":"2.1.227","model":"claude-sonnet-5","capabilities":[]}),
        json!({"type":"stream_event","session_id":session,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hello"}}}),
        json!({"type":"rate_limit_event","session_id":session,"rate_limit_info":{"status":"allowed_warning","rateLimitType":"five_hour","utilization":0.8,"resetsAt":1_800_000_000}}),
        json!({"type":"result","subtype":"success","session_id":session,"is_error":false,"result":"hello","errors":[],"usage":{"input_tokens":10,"output_tokens":4}}),
    ].into_iter().map(|value| value.to_string()).collect()
}
struct AbortOnDrop(tokio::task::AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn exchange_turn(fixture: &Fixture, id: SessionId, backend: &NativeBackend) -> usize {
    let turn_id = TurnId::new();
    let command = CommandEnvelope {
        command_id: CommandId::new(),
        actor_id: fixture.admin.actor_id,
        session_id: id,
        command: HarnessCommand::SendMessage {
            turn_id,
            text: "say hello".into(),
        },
    };
    fixture
        .server
        .command(&fixture.admin, command.clone())
        .await
        .unwrap();
    fixture
        .server
        .command(&fixture.admin, command)
        .await
        .unwrap();
    let events = wait_events(fixture, id, |events| events.iter().any(|e| matches!(e.event, HarnessEvent::TurnCompleted { turn_id: t, is_success: true, .. } if t == turn_id))).await;
    assert!(events.iter().any(|e| matches!(&e.event, HarnessEvent::TextDelta { turn_id: t, text } if *t == turn_id && text == "hello")));
    let usage = events
        .iter()
        .find_map(|e| match &e.event {
            HarnessEvent::UsageObserved {
                turn_id: t,
                observation,
            } if *t == turn_id => Some(observation),
            _ => None,
        })
        .unwrap();
    assert_eq!(usage.tokens.input, Some(10));
    assert_eq!(usage.tokens.output, Some(4));
    assert_eq!(usage.tokens.cache_read, None);
    assert!(
        events
            .windows(2)
            .all(|pair| pair[1].sequence == pair[0].sequence + 1)
    );
    let process = orch_runtime::RuntimeProcessId::parse("scripted:1").unwrap();
    let writes = backend.0.writes(&process).await.unwrap();
    let messages: Vec<Value> = writes
        .iter()
        .map(|bytes| serde_json::from_slice(bytes).unwrap())
        .collect();
    assert_eq!(
        messages
            .iter()
            .filter(|value| value["type"] == "user")
            .count(),
        1
    );
    assert_eq!(
        messages
            .iter()
            .find(|value| value["type"] == "user")
            .unwrap()["message"]["content"][0]["text"],
        "say hello"
    );
    events.len()
}

async fn terminate_and_flush(
    fixture: &Fixture,
    id: SessionId,
    manager: &SessionManager,
    backend: &NativeBackend,
    spool: &std::path::Path,
    event_count: usize,
) {
    fixture
        .server
        .command(
            &fixture.admin,
            CommandEnvelope {
                command_id: CommandId::new(),
                actor_id: fixture.admin.actor_id,
                session_id: id,
                command: HarnessCommand::Terminate,
            },
        )
        .await
        .unwrap();
    loop {
        if fixture
            .server
            .session(&fixture.admin, &id.to_string())
            .await
            .unwrap()
            .value
            .status
            == "stopped"
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(backend.0.specs().await.len(), 1);
    loop {
        let snapshot: Value =
            serde_json::from_slice(&std::fs::read(spool.join("replay.json")).unwrap()).unwrap();
        if snapshot["state"]["assignments"] == 3
            && snapshot["state"]["pending"].as_array().unwrap().is_empty()
        {
            assert_eq!(
                snapshot["state"]["acknowledged_events"],
                snapshot["state"]["events"]
            );
            assert!(snapshot["state"]["events"].as_u64().unwrap() >= event_count as u64);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Once Gatehouse acknowledges all events, the local usage journal compacts delivered records
    // while retaining session ownership checks.
    assert_eq!(
        manager
            .usage_records(fixture.admin.actor_id, id)
            .await
            .unwrap()
            .len(),
        0
    );
    assert!(manager.usage_records(ActorId::new(), id).await.is_err());
}

async fn assert_usage_api(fixture: &Fixture, session: SessionId) {
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt as _;
    let response = mochiba_router::router(fixture.server.clone())
        .oneshot(
            Request::builder()
                .uri(format!("/api/v1/sessions/{session}/usage"))
                .header("authorization", format!("Bearer {}", "b".repeat(64)))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    let body: Value =
        serde_json::from_slice(&to_bytes(response.into_body(), 65536).await.unwrap()).unwrap();
    assert!(body["provider_spend"].is_null());
    let accounts = body["account_observations"].as_array().unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0]["windows"][0]["used"], 8000);
    assert_eq!(accounts[0]["windows"][0]["unit"], "basis_points");
    assert_eq!(body["observations"].as_array().unwrap().len(), 1);
}
