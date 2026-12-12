use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::{
    ApprovalDecision, ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions,
    ProviderSessionId, SessionIdentity, SessionStatus, TurnId,
};
use orch_driver::{DriverLaunchContext, HarnessDriver, ProbeRequest};
use orch_runtime::{BackendKind, ProcessSignal, RuntimeProcessId};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{CodexDriver, CodexDriverConfig};

#[test]
fn driver_config_validates_operator_controlled_values() {
    assert!(
        CodexDriver::from_config(CodexDriverConfig {
            executable: "codex".to_owned(),
            termination_grace: Duration::ZERO,
        })
        .is_err()
    );
    assert!(CodexDriver::new("\0codex").is_err());
}

#[tokio::test]
async fn probe_reports_only_the_tested_cli_range() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["codex-cli 0.146.1"])],
    ));
    let report = CodexDriver::default()
        .probe(backend.clone(), ProbeRequest::default())
        .await
        .unwrap();
    assert_eq!(report.version.as_deref(), Some("0.146.1"));
    assert_eq!(report.harness, HarnessKind::Codex);
    assert!(report.capabilities.is_resume_supported);
    assert!(!report.capabilities.is_resize_supported);
    let specs = backend.specs().await;
    assert_eq!(specs[0].arguments, ["--version"]);
}

#[tokio::test]
async fn launch_rejects_a_server_outside_the_tested_cli_range() {
    for (user_agent, expected) in [
        ("gatehouse/0.147.0 (codex-test)", "outside tested range"),
        ("codex-test", "did not report a version"),
    ] {
        let temporary = TempDir::new().unwrap();
        let mut lines = bootstrap_lines("thread-1");
        lines[0] = json!({"id": 1, "result": {"codexHome": "/home/agent/.codex",
            "platformFamily": "unix", "platformOs": "linux", "userAgent": user_agent}})
        .to_string();
        let backend = Arc::new(ScriptedBackend::new(
            BackendKind::Local,
            [ProcessScript::stdout_lines(lines)],
        ));
        let result = CodexDriver::default()
            .launch(backend.clone(), local_context(&temporary, None))
            .await;
        let Err(error) = result else {
            panic!("{user_agent} was accepted")
        };
        assert!(error.to_string().contains(expected), "{error}");
        assert!(backend.writes(&process_id()).await.is_none());
    }
}

#[tokio::test]
async fn probe_rejects_an_unverified_cli_version() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["codex-cli 0.147.0"])],
    ));
    assert!(
        CodexDriver::default()
            .probe(backend, ProbeRequest::default())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn launch_performs_stable_handshake_and_starts_a_thread() {
    let temporary = TempDir::new().unwrap();
    let (session, backend) = launch(&temporary, bootstrap_lines("thread-1"), None).await;
    let event = session.next_event().await.unwrap().unwrap();
    let HarnessEvent::Ready {
        provider_session_id,
        capabilities,
    } = event
    else {
        panic!("expected ready event");
    };
    assert_eq!(provider_session_id.as_str(), "thread-1");
    assert_eq!(capabilities.models, ["gpt-test"]);

    let specs = backend.specs().await;
    assert_eq!(
        specs[0].arguments,
        ["app-server", "--listen", "stdio://", "-c", "mcp_servers={}"]
    );
    let environment = specs[0].environment.iter().collect::<Vec<_>>();
    assert!(environment.iter().any(|(name, value)| {
        *name == "HOME" && value.expose() == temporary.path().join("home").to_str().unwrap()
    }));
    let writes = writes(&backend).await;
    assert_eq!(writes[0]["method"], "initialize");
    assert_eq!(writes[0]["params"]["capabilities"]["experimentalApi"], true);
    assert_eq!(writes[1]["method"], "initialized");
    assert_eq!(writes[2]["method"], "model/list");
    assert_eq!(writes[3]["method"], "thread/start");
    assert_eq!(writes[3]["params"]["sandbox"], "workspace-write");
}

#[tokio::test]
async fn gateway_launch_passes_responses_configuration_without_embedding_a_key() {
    let temporary = TempDir::new().unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(bootstrap_lines(
            "thread-gateway",
        ))],
    ));
    let context = DriverLaunchContext {
        session_id: gatehouse_wire::SessionId::new(),
        harness: HarnessKind::Codex,
        workspace: temporary.path().join("workspace"),
        home: temporary.path().join("home"),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions {
            provider_endpoint: Some(gatehouse_wire::ProviderEndpoint {
                protocol: Some(gatehouse_wire::ProviderProtocol::OpenAiResponses),
                url: "https://gateway.example.test/codex/v1".into(),
                models: vec!["gateway-model".into()],
            }),
            model: Some("gpt-test".into()),
            ..HarnessOptions::default()
        },
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    let session = CodexDriver::default()
        .launch(backend.clone(), context)
        .await
        .unwrap();
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::Ready { capabilities, .. }) if capabilities.models == ["gateway-model", "gpt-test"])
    );
    let specs = backend.specs().await;
    let arguments = &specs[0].arguments;
    assert_eq!(&arguments[..3], ["app-server", "--listen", "stdio://"]);
    for setting in [
        "model_provider=\"gatehouse\"",
        "model_providers.gatehouse.base_url=\"https://gateway.example.test/codex/v1\"",
        "model_providers.gatehouse.env_key=\"OPENAI_API_KEY\"",
        "model_providers.gatehouse.wire_api=\"responses\"",
        "model_providers.gatehouse.requires_openai_auth=false",
    ] {
        assert!(arguments.windows(2).any(|pair| pair == ["-c", setting]));
    }
    session.ensure_terminated().await.unwrap();
}

#[tokio::test]
async fn launch_resumes_the_explicit_provider_thread() {
    let temporary = TempDir::new().unwrap();
    let provider_id = ProviderSessionId::parse("thread-existing").unwrap();
    let (_session, backend) = launch(
        &temporary,
        bootstrap_lines("thread-existing"),
        Some(provider_id),
    )
    .await;
    let writes = writes(&backend).await;
    assert_eq!(writes[3]["method"], "thread/resume");
    assert_eq!(writes[3]["params"]["threadId"], "thread-existing");
}

#[tokio::test]
async fn turn_events_keep_gatehouse_and_provider_ids_correlated() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend(turn_lifecycle_lines());
    let (session, _backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));

    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "Run tests".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::Status {
            status: SessionStatus::Running
        }
    );
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::TextDelta { turn_id: observed, ref text }
            if observed == turn_id && text == "hello"
    ));
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::ReasoningDelta { turn_id: observed, ref text }
            if observed == turn_id && text == "thinking"
    ));
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::ToolStarted { turn_id: observed, ref tool_id, .. }
            if observed == turn_id && tool_id == "item-1"
    ));
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::ToolCompleted { turn_id: observed, is_success: true, .. }
            if observed == turn_id
    ));
    assert_eq!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::Usage {
            turn_id,
            input_tokens: 10,
            output_tokens: 4,
        }
    );
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::UsageObserved { observation, .. })
        if observation.mode == gatehouse_wire::CounterMode::Cumulative
        && observation.tokens.input == Some(10) && observation.scope_id == "thread-1")
    );
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::TurnCompleted { turn_id: observed, is_success: true, .. }
            if observed == turn_id
    ));
}

#[tokio::test]
async fn interrupt_uses_the_acknowledged_provider_turn_id() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([
        json!({"id": 4, "result": {"turn": {"id": "provider-turn"}}}).to_string(),
        turn_started().to_string(),
        json!({"id": 5, "result": {}}).to_string(),
    ]);
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Work".to_owned(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    session.send(HarnessCommand::Interrupt).await.unwrap();
    let writes = writes(&backend).await;
    assert_eq!(writes[5]["method"], "turn/interrupt");
    assert_eq!(writes[5]["params"]["turnId"], "provider-turn");
}

#[tokio::test]
async fn steering_only_targets_the_acknowledged_active_turn() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([
        json!({"id":4,"result":{"turn":{"id":"provider-turn"}}}).to_string(),
        turn_started().to_string(),
    ]);
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    session.next_event().await.unwrap();
    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "Draft an outline".into(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    assert!(
        session
            .send(HarnessCommand::SteerMessage {
                turn_id: TurnId::new(),
                text: "stale".into()
            })
            .await
            .is_err()
    );
    session
        .send(HarnessCommand::SteerMessage {
            turn_id,
            text: "Include the appendix".into(),
        })
        .await
        .unwrap();
    let messages = writes(&backend).await;
    assert_eq!(messages[5]["method"], "turn/steer");
    assert_eq!(messages[5]["params"]["expectedTurnId"], "provider-turn");
    assert_eq!(
        messages[5]["params"]["input"][0]["text"],
        "Include the appendix"
    );
}

#[tokio::test]
async fn approvals_are_answered_once_with_the_provider_request_id() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([
        json!({"id": 4, "result": {"turn": {"id": "provider-turn"}}}).to_string(),
        turn_started().to_string(),
        json!({
            "id": "approval-1",
            "method": "item/commandExecution/requestApproval",
            "params": {
                "threadId": "thread-1",
                "turnId": "provider-turn",
                "itemId": "item-1",
                "startedAtMs": 1,
                "command": "cargo test"
            }
        })
        .to_string(),
    ]);
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Test".to_owned(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    let event = session.next_event().await.unwrap().unwrap();
    let HarnessEvent::ApprovalRequested { request_id, .. } = event else {
        panic!("expected approval");
    };
    session
        .send(HarnessCommand::RespondApproval {
            request_id,
            decision: ApprovalDecision::AllowSession,
        })
        .await
        .unwrap();
    assert!(
        session
            .send(HarnessCommand::RespondApproval {
                request_id,
                decision: ApprovalDecision::Deny,
            })
            .await
            .is_err()
    );
    let writes = writes(&backend).await;
    assert_eq!(
        writes[5],
        json!({"id": "approval-1", "result": {"decision": "acceptForSession"}})
    );
}

#[tokio::test]
async fn tool_user_input_is_mapped_to_the_question_id() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([
        json!({"id": 4, "result": {"turn": {"id": "provider-turn"}}}).to_string(),
        turn_started().to_string(),
        json!({
            "id": 88,
            "method": "item/tool/requestUserInput",
            "params": {
                "threadId": "thread-1",
                "turnId": "provider-turn",
                "itemId": "item-input",
                "questions": [{"id": "choice", "header": "Choice", "question": "Pick one"}]
            }
        })
        .to_string(),
    ]);
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Ask".to_owned(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    let HarnessEvent::UserInputRequested { request_id, .. } =
        session.next_event().await.unwrap().unwrap()
    else {
        panic!("expected user input");
    };
    session
        .send(HarnessCommand::RespondUserInput {
            request_id,
            value: "first".to_owned(),
        })
        .await
        .unwrap();
    let writes = writes(&backend).await;
    assert_eq!(
        writes[5],
        json!({"id": 88, "result": {"answers": {"choice": {"answers": ["first"]}}}})
    );
}

#[tokio::test]
async fn permission_denial_returns_an_empty_grant() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([
        json!({"id": 4, "result": {"turn": {"id": "provider-turn"}}}).to_string(),
        turn_started().to_string(),
        json!({
            "id": 89,
            "method": "item/permissions/requestApproval",
            "params": {
                "threadId": "thread-1",
                "turnId": "provider-turn",
                "itemId": "item-permission",
                "startedAtMs": 1,
                "cwd": "/workspace",
                "permissions": {"network": {"enabled": true}}
            }
        })
        .to_string(),
    ]);
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Ask".to_owned(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    let HarnessEvent::ApprovalRequested { request_id, .. } =
        session.next_event().await.unwrap().unwrap()
    else {
        panic!("expected approval");
    };
    session
        .send(HarnessCommand::RespondApproval {
            request_id,
            decision: ApprovalDecision::Deny,
        })
        .await
        .unwrap();
    let writes = writes(&backend).await;
    assert_eq!(
        writes[5],
        json!({"id": 89, "result": {"permissions": {}, "scope": "turn"}})
    );
}

#[tokio::test]
async fn unknown_notifications_are_opaque_and_requests_fail_closed() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([
        json!({"method": "future/notification", "params": {"value": 1}}).to_string(),
        json!({"id": "future-1", "method": "future/privileged", "params": {}}).to_string(),
    ]);
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::Opaque { ref provider_type, .. } if provider_type == "future/notification"
    ));
    assert!(matches!(
        session.next_event().await.unwrap().unwrap(),
        HarnessEvent::Error { ref code, .. } if code == "codex_unsupported_request"
    ));
    let writes = writes(&backend).await;
    assert_eq!(
        writes[4],
        json!({"id": "future-1", "error": {"code": -32601, "message": "Method not supported"}})
    );
}

#[tokio::test]
async fn malformed_json_disconnects_with_a_protocol_error() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.push("not-json".to_owned());
    let (session, _backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    assert!(session.next_event().await.is_err());
}

#[tokio::test]
async fn termination_is_idempotent_and_signals_the_runtime() {
    let temporary = TempDir::new().unwrap();
    let (session, backend) = launch(&temporary, bootstrap_lines("thread-1"), None).await;
    session.ensure_terminated().await.unwrap();
    session.ensure_terminated().await.unwrap();
    let signals = backend.signals(&process_id()).await.unwrap();
    assert_eq!(signals, [ProcessSignal::Terminate]);
}

async fn launch(
    temporary: &TempDir,
    lines: Vec<String>,
    resume_provider_session_id: Option<ProviderSessionId>,
) -> (Arc<dyn orch_driver::HarnessSession>, Arc<ScriptedBackend>) {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(lines)],
    ));
    let session = CodexDriver::default()
        .launch(
            backend.clone(),
            local_context(temporary, resume_provider_session_id),
        )
        .await
        .unwrap();
    (session, backend)
}

fn local_context(
    temporary: &TempDir,
    resume_provider_session_id: Option<ProviderSessionId>,
) -> DriverLaunchContext {
    DriverLaunchContext {
        session_id: gatehouse_wire::SessionId::new(),
        harness: HarnessKind::Codex,
        workspace: temporary.path().join("workspace"),
        home: temporary.path().join("home"),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions {
            model: Some("gpt-test".to_owned()),
            ..HarnessOptions::default()
        },
        resume_provider_session_id,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    }
}

fn bootstrap_lines(thread_id: &str) -> Vec<String> {
    vec![
        json!({
            "id": 1,
            "result": {
                "codexHome": "/home/agent/.codex",
                "platformFamily": "unix",
                "platformOs": "linux",
                "userAgent": "gatehouse/0.146.1 (codex-test)"
            }
        })
        .to_string(),
        json!({
            "id": 2,
            "result": {"data": [{"model": "gpt-test"}], "nextCursor": null}
        })
        .to_string(),
        json!({"id": 3, "result": {"thread": {"id": thread_id}}}).to_string(),
    ]
}

fn turn_started() -> Value {
    json!({
        "method": "turn/started",
        "params": {
            "threadId": "thread-1",
            "turn": {"id": "provider-turn", "status": "inProgress", "items": []}
        }
    })
}

fn turn_lifecycle_lines() -> Vec<String> {
    vec![
        json!({"id": 4, "result": {"turn": {"id": "provider-turn"}}}).to_string(),
        turn_started().to_string(),
        json!({
            "method": "item/agentMessage/delta",
            "params": {"threadId": "thread-1", "turnId": "provider-turn", "itemId": "agent-1", "delta": "hello"}
        })
        .to_string(),
        json!({
            "method": "item/reasoning/summaryTextDelta",
            "params": {"threadId": "thread-1", "turnId": "provider-turn", "itemId": "reason-1", "summaryIndex": 0, "delta": "thinking"}
        })
        .to_string(),
        json!({
            "method": "item/started",
            "params": {"threadId": "thread-1", "turnId": "provider-turn", "startedAtMs": 1, "item": {"id": "item-1", "type": "commandExecution", "command": "cargo test", "status": "inProgress"}}
        })
        .to_string(),
        json!({
            "method": "item/completed",
            "params": {"threadId": "thread-1", "turnId": "provider-turn", "completedAtMs": 2, "item": {"id": "item-1", "type": "commandExecution", "command": "cargo test", "status": "completed", "aggregatedOutput": "ok"}}
        })
        .to_string(),
        json!({
            "method": "thread/tokenUsage/updated",
            "params": {"threadId": "thread-1", "turnId": "provider-turn", "tokenUsage": {"total": {"inputTokens": 10, "outputTokens": 4}}}
        })
        .to_string(),
        json!({
            "method": "turn/completed",
            "params": {"threadId": "thread-1", "turn": {"id": "provider-turn", "status": "completed", "items": [], "error": null}}
        })
        .to_string(),
    ]
}

async fn writes(backend: &ScriptedBackend) -> Vec<Value> {
    backend
        .writes(&process_id())
        .await
        .unwrap()
        .iter()
        .map(|line| serde_json::from_slice(line).unwrap())
        .collect()
}

fn process_id() -> RuntimeProcessId {
    RuntimeProcessId::parse("scripted:1").unwrap()
}

#[tokio::test]
async fn model_selection_is_confirmed_before_the_next_rich_turn() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend(turn_lifecycle_lines());
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    session
        .send(HarnessCommand::SelectModel {
            model: "gpt-next".into(),
        })
        .await
        .unwrap();
    assert_eq!(writes(&backend).await.len(), 4);
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ModelChanged {
            model: "gpt-next".into()
        })
    );
    session
        .send(HarnessCommand::SendRichMessage {
            turn_id: TurnId::new(),
            text: String::new(),
            images: vec![gatehouse_wire::ImageAttachment {
                image_id: gatehouse_wire::RequestId::new(),
                media_type: "image/png".into(),
                data_base64: "aW1hZ2U=".into(),
            }],
        })
        .await
        .unwrap();
    let writes = writes(&backend).await;
    assert_eq!(writes[4]["params"]["model"], "gpt-next");
    assert_eq!(
        writes[4]["params"]["input"][0],
        json!({"type":"image", "url":"data:image/png;base64,aW1hZ2U="})
    );
}

#[tokio::test]
async fn rejected_turn_completes_and_allows_a_followup() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.push(json!({"id":4,"error":{"code":-32602,"message":"Invalid model"}}).to_string());
    let (session, backend) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ControlsAvailable { .. })
    ));
    let turn = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id: turn,
            text: "Test".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Error { .. })
    ));
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::TurnCompleted { turn_id, is_success: false, .. }) if turn_id == turn)
    );
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Try again".into(),
        })
        .await
        .unwrap();
    assert_eq!(writes(&backend).await.last().unwrap()["id"], 5);
}

#[tokio::test]
async fn effort_and_permissions_are_applied_to_next_turn_and_can_be_reset() {
    use gatehouse_wire::{ApprovalPolicy, Effort};
    let temporary = TempDir::new().unwrap();
    let (session, backend) = launch_controls(&temporary).await;
    session.next_event().await.unwrap();
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::ControlsAvailable { model_efforts, approval_policies })
        if model_efforts["gpt-test"] == [Effort::Medium, Effort::High] && approval_policies.contains(&ApprovalPolicy::FullAccess))
    );
    assert!(
        session
            .send(HarnessCommand::SelectEffort {
                effort: Some(Effort::Max)
            })
            .await
            .is_err()
    );
    assert!(
        session
            .send(HarnessCommand::SetApprovalPolicy {
                policy: ApprovalPolicy::Auto
            })
            .await
            .is_err()
    );
    session
        .send(HarnessCommand::SelectEffort {
            effort: Some(Effort::High),
        })
        .await
        .unwrap();
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::EffortChanged {
            effort: Some(Effort::High)
        })
    );
    session
        .send(HarnessCommand::SetApprovalPolicy {
            policy: ApprovalPolicy::FullAccess,
        })
        .await
        .unwrap();
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ApprovalPolicyChanged {
            policy: ApprovalPolicy::FullAccess
        })
    );
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "First".into(),
        })
        .await
        .unwrap();
    let sent = writes(&backend).await;
    assert_eq!(sent[4]["params"]["effort"], "high");
    assert_eq!(sent[4]["params"]["approvalPolicy"], "never");
    assert_eq!(
        sent[4]["params"]["sandboxPolicy"]["type"],
        "dangerFullAccess"
    );
    loop {
        if matches!(
            session.next_event().await.unwrap(),
            Some(HarnessEvent::TurnCompleted { .. })
        ) {
            break;
        }
    }
    session
        .send(HarnessCommand::SelectEffort { effort: None })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    session
        .send(HarnessCommand::SetApprovalPolicy {
            policy: ApprovalPolicy::OnRequest,
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Second".into(),
        })
        .await
        .unwrap();
    let sent = writes(&backend).await;
    let params = &sent.last().unwrap()["params"];
    assert_eq!(params["effort"], "medium");
    assert_eq!(params["approvalPolicy"], "on-request");
    assert_eq!(params["sandboxPolicy"]["type"], "workspaceWrite");
    assert_eq!(
        params["sandboxPolicy"]["writableRoots"][0],
        temporary.path().join("workspace").to_str().unwrap()
    );
}

#[tokio::test]
async fn full_access_cannot_be_selected_without_a_session_grant() {
    let temporary = TempDir::new().unwrap();
    let (session, _) = launch(&temporary, bootstrap_lines("thread-1"), None).await;
    assert!(
        session
            .send(HarnessCommand::SetApprovalPolicy {
                policy: gatehouse_wire::ApprovalPolicy::FullAccess
            })
            .await
            .is_err()
    );
}

async fn launch_controls(
    temporary: &TempDir,
) -> (Arc<dyn orch_driver::HarnessSession>, Arc<ScriptedBackend>) {
    use gatehouse_wire::ApprovalPolicy;
    let mut lines = bootstrap_lines("thread-1");
    lines[1] = json!({"id":2,"result":{"data":[{"model":"gpt-test",
        "isDefault":true,"defaultReasoningEffort":"medium",
        "supportedReasoningEfforts":[{"reasoningEffort":"medium"},{"reasoningEffort":"high"}]}]}})
    .to_string();
    lines.extend(turn_lifecycle_lines());
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(lines)],
    ));
    let context = DriverLaunchContext {
        session_id: gatehouse_wire::SessionId::new(),
        harness: HarnessKind::Codex,
        workspace: temporary.path().join("workspace"),
        home: temporary.path().join("home"),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions {
            allowed_approval_policies: [ApprovalPolicy::OnRequest, ApprovalPolicy::FullAccess]
                .into(),
            ..Default::default()
        },
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    };
    let session = CodexDriver::default()
        .launch(backend.clone(), context)
        .await
        .unwrap();
    (session, backend)
}

#[tokio::test]
async fn native_plan_selects_read_only_then_restores_the_session_sandbox() {
    let temp = TempDir::new().unwrap();
    let (session, backend) = launch_controls(&temp).await;
    assert!(
        matches!(session.next_event().await.unwrap(),Some(HarnessEvent::Ready{capabilities,..}) if capabilities.planning_method.is_some())
    );
    session.next_event().await.unwrap();
    for (enabled, native_mode, sandbox) in [
        (true, "plan", "readOnly"),
        (false, "default", "workspaceWrite"),
    ] {
        session
            .send(HarnessCommand::SetPlanMode { enabled })
            .await
            .unwrap();
        assert_eq!(
            session.next_event().await.unwrap(),
            Some(HarnessEvent::PlanModeChanged { enabled })
        );
        session
            .send(HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: "Review the change.".into(),
            })
            .await
            .unwrap();
        let frames = writes(&backend).await;
        let params = &frames.last().unwrap()["params"];
        assert_eq!(
            params["collaborationMode"],
            json!({"mode":native_mode,"settings":{"model":"gpt-test","reasoning_effort":null,"developer_instructions":null}})
        );
        assert_eq!(params["sandboxPolicy"]["type"], sandbox);
        if enabled {
            assert!(
                session
                    .send(HarnessCommand::SetPlanMode { enabled: false })
                    .await
                    .is_err()
            );
            loop {
                if matches!(
                    session.next_event().await.unwrap(),
                    Some(HarnessEvent::TurnCompleted { .. })
                ) {
                    break;
                }
            }
        }
    }
}

#[tokio::test]
async fn native_plan_item_keeps_its_turn() {
    let temporary = TempDir::new().unwrap();
    let mut lines = bootstrap_lines("thread-1");
    lines.extend([json!({"id":4,"result":{"turn":{"id":"provider-turn"}}}),turn_started(),
        json!({"method":"item/completed","params":{"threadId":"thread-1","turnId":"provider-turn","item":{"type":"plan","id":"plan-1","text":"Review the patch."}}})].map(|v| v.to_string()));
    let (session, _) = launch(&temporary, lines, None).await;
    session.next_event().await.unwrap();
    session.next_event().await.unwrap();
    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "Plan it".into(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::PlanProposed {
            turn_id,
            text: "Review the patch.".into()
        })
    );
}

#[tokio::test]
async fn codex_mcp_lockdown_and_controlled_injection() {
    let temporary = TempDir::new().unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(bootstrap_lines(
            "thread-mcp-off",
        ))],
    ));
    let _session = CodexDriver::default()
        .launch(backend.clone(), local_context(&temporary, None))
        .await
        .unwrap();
    let off_spec = &backend.specs().await[0];
    assert!(
        off_spec
            .arguments
            .windows(2)
            .any(|pair| pair == ["-c", "mcp_servers={}"])
    );

    let backend_on = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(bootstrap_lines(
            "thread-mcp-on",
        ))],
    ));
    let secret = "cafebabe".repeat(8);
    let mut ctx = local_context(&temporary, None);
    ctx.mcp_bridge = Some(orch_driver::McpBridgeInjection {
        transport: orch_driver::McpBridgeTransport::Stdio {
            command: "gatehouse".into(),
            args: vec!["mcp-bridge".into()],
        },
        env_vars: vec![(
            "MOCHIBA_MCP_TOKEN".into(),
            orch_runtime::EnvironmentValue::Secret(orch_runtime::SecretString::new(secret.clone())),
        )],
        mcp_ca_pem: None,
        http_bearer_secret: None,
    });
    let _session_on = CodexDriver::default()
        .launch(backend_on.clone(), ctx)
        .await
        .unwrap();
    let on_spec = &backend_on.specs().await[0];
    assert!(
        on_spec
            .arguments
            .iter()
            .any(|arg| arg == "mcp_servers.mochiba.command=\"gatehouse\"")
    );
    assert!(
        on_spec
            .arguments
            .iter()
            .any(|arg| arg.contains("mcp_servers.mochiba.env_vars=")
                && arg.contains("MOCHIBA_MCP_TOKEN"))
    );
    assert!(!on_spec.arguments.iter().any(|arg| arg.contains(&secret)));
}

#[tokio::test]
async fn codex_injects_external_mcp_servers_with_env_vars_and_zero_secrets_in_argv() {
    let temporary = TempDir::new().unwrap();
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(bootstrap_lines(
            "thread-ext-mcp",
        ))],
    ));
    let secret = "codex-ext-secret-value";
    let mut ctx = local_context(&temporary, None);
    ctx.external_mcp_servers
        .push(orch_driver::ExternalMcpInjection {
            id: "git-mcp".into(),
            transport: orch_driver::McpBridgeTransport::Stdio {
                command: "/usr/local/bin/gatehouse".into(),
                args: vec![
                    "mcp-bridge".into(),
                    "--stdio-proxy".into(),
                    "--config-env".into(),
                    "MOCHIBA_EXT_MCP_CFG_0".into(),
                ],
            },
            env_vars: vec![
                (
                    "MOCHIBA_EXT_MCP_CFG_0".into(),
                    orch_runtime::EnvironmentValue::Plain("{\"server_id\":\"git-mcp\"}".into()),
                ),
                (
                    "MOCHIBA_EXT_MCP_SECRET_0_0".into(),
                    orch_runtime::EnvironmentValue::Secret(orch_runtime::SecretString::new(secret)),
                ),
            ],
            timeout_seconds: 45,
        });
    let _session = CodexDriver::default()
        .launch(backend.clone(), ctx)
        .await
        .unwrap();
    let spec = &backend.specs().await[0];
    assert!(
        spec.arguments
            .windows(2)
            .any(|pair| pair == ["-c", "mcp_servers={}"])
    );
    assert!(
        spec.arguments
            .iter()
            .any(|arg| arg == "mcp_servers.git-mcp.command=\"/usr/local/bin/gatehouse\"")
    );
    assert!(spec.arguments.iter().any(|arg| {
        arg.starts_with("mcp_servers.git-mcp.env_vars=")
            && arg.contains("MOCHIBA_EXT_MCP_CFG_0")
            && arg.contains("MOCHIBA_EXT_MCP_SECRET_0_0")
    }));
    assert!(
        spec.arguments
            .iter()
            .any(|arg| arg == "mcp_servers.git-mcp.tool_timeout_sec=45")
    );
    assert!(!spec.arguments.iter().any(|arg| arg.contains(secret)));
}
