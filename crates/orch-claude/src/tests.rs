use std::sync::Arc;

use gatehouse_wire::{
    ApprovalDecision, ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind, HarnessOptions,
    ProviderSessionId, SessionId, SessionIdentity, SessionStatus, TurnId,
};
use orch_driver::{DriverLaunchContext, HarnessDriver, ProbeRequest};
use orch_runtime::{BackendKind, ProcessSignal, RuntimeProcessId};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};

use crate::{ClaudeDriver, ClaudeDriverConfig};

const PROVIDER_SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";

#[tokio::test]
async fn probe_parses_supported_versions_and_uses_an_isolated_spec() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["2.1.227 (Claude Code)"])],
    ));
    let report = ClaudeDriver::default()
        .probe(backend.clone(), ProbeRequest::default())
        .await
        .unwrap();
    assert_eq!(report.version.as_deref(), Some("2.1.227"));
    assert!(report.capabilities.is_resume_supported);
    assert!(report.capabilities.is_steering_supported);
    let specs = backend.specs().await;
    assert_eq!(specs[0].arguments, ["--version"]);
    assert_eq!(specs[0].network, orch_runtime::NetworkPolicy::Outbound);
}

#[tokio::test]
async fn probe_rejects_protocol_versions_without_capability_discovery() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["2.1.204 (Claude Code)"])],
    ));
    assert!(
        ClaudeDriver::default()
            .probe(backend, ProbeRequest::default())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn launch_uses_safe_headless_arguments_and_explicit_resume() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines([init_line(&[
            "interrupt_receipt_v1",
        ])])],
    ));
    let mut context = local_context();
    context.options.model = Some("claude-sonnet-5".to_owned());
    context.options.max_turns = Some(25);
    context.options.additional_directories = vec!["/tmp/shared".to_owned()];
    context.options.provider_endpoint = Some(gatehouse_wire::ProviderEndpoint {
        protocol: Some(gatehouse_wire::ProviderProtocol::AnthropicMessages),
        url: "https://gateway.example.test/claude".into(),
        models: vec!["claude-sonnet-5".into()],
    });
    context.resume_provider_session_id =
        Some(ProviderSessionId::parse(PROVIDER_SESSION_ID.to_owned()).unwrap());
    let session = ClaudeDriver::default()
        .launch(backend.clone(), context)
        .await
        .unwrap();
    let spec = &backend.specs().await[0];
    assert!(spec.environment.iter().any(|(name, value)| {
        name == "ANTHROPIC_BASE_URL" && value.expose() == "https://gateway.example.test/claude"
    }));
    for expected in [
        "--print",
        "--input-format=stream-json",
        "--output-format=stream-json",
        "--permission-prompt-tool=stdio",
        "--permission-mode=default",
        "--strict-mcp-config",
        "--model=claude-sonnet-5",
        "--max-turns=25",
        "--add-dir=/tmp/shared",
        "--resume=550e8400-e29b-41d4-a716-446655440000",
    ] {
        assert!(spec.arguments.iter().any(|argument| argument == expected));
    }
    assert!(!spec.arguments.iter().any(|argument| {
        argument.contains("dangerously-skip-permissions") || argument.contains("token")
    }));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
}

#[tokio::test]
async fn docker_launch_keeps_the_same_protocol_inside_the_pinned_image() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Docker,
        [ProcessScript::stdout_lines([init_line(&[])])],
    ));
    let mut context = local_context();
    context.execution = ExecutionTarget::Docker {
        image: format!("claude-runtime@sha256:{}", "a".repeat(64)),
        uid: 1000,
        gid: 1000,
    };
    ClaudeDriver::default()
        .launch(backend.clone(), context)
        .await
        .unwrap();
    let specs = backend.specs().await;
    assert!(specs[0].container_image.is_some());
    assert_eq!(
        specs[0].working_directory,
        std::path::Path::new("/workspace")
    );
    assert!(specs[0].arguments.contains(&"--print".to_owned()));
}

#[tokio::test]
async fn stream_messages_normalize_without_replaying_full_text() {
    let lines = [
        init_line(&[]),
        json!({
            "type": "system", "subtype": "session_state_changed", "state": "running",
            "session_id": PROVIDER_SESSION_ID
        })
        .to_string(),
        json!({
            "type": "stream_event", "session_id": PROVIDER_SESSION_ID,
            "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "hel"}}
        })
        .to_string(),
        json!({
            "type": "assistant", "session_id": PROVIDER_SESSION_ID,
            "message": {"content": [
                {"type": "text", "text": "hello"},
                {"type": "tool_use", "id": "tool-1", "name": "Read", "input": {"file_path": "README.md"}}
            ]}
        })
        .to_string(),
        json!({
            "type": "user", "session_id": PROVIDER_SESSION_ID,
            "message": {"content": [{
                "type": "tool_result", "tool_use_id": "tool-1", "content": "contents", "is_error": false
            }]}
        })
        .to_string(),
        result_line(false, "success", Some("complete")),
        json!({"type": "future_event", "value": 42}).to_string(),
    ];
    let (backend, session) = launch_with_lines(lines).await;
    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "inspect".to_owned(),
        })
        .await
        .unwrap();
    let events = collect_events(&session, 9).await;
    assert!(matches!(events[0], HarnessEvent::Ready { .. }));
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, HarnessEvent::TextDelta { .. }))
            .count(),
        1
    );
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::ToolStarted { name, .. } if name == "Read"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::ToolCompleted {
            is_success: true,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        HarnessEvent::Opaque { provider_type, .. } if provider_type == "future_event"
    )));
    assert_eq!(backend.writes(&process_id()).await.unwrap().len(), 2);
}

#[tokio::test]
async fn permission_approval_round_trips_over_the_control_channel() {
    let permission = json!({
        "type": "control_request",
        "request_id": "provider-request-1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "tool_use_id": "tool-1",
            "input": {"command": "cargo test"},
            "title": "Run the test suite"
        }
    })
    .to_string();
    let (backend, session) = launch_with_lines([init_line(&[]), permission]).await;
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "test".to_owned(),
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Status {
            status: SessionStatus::WaitingForApproval
        })
    );
    let Some(HarnessEvent::ApprovalRequested { request_id, .. }) =
        session.next_event().await.unwrap()
    else {
        panic!("expected approval request");
    };
    session
        .send(HarnessCommand::RespondApproval {
            request_id,
            decision: ApprovalDecision::AllowSession,
        })
        .await
        .unwrap();
    let writes = backend.writes(&process_id()).await.unwrap();
    let response: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
    assert_eq!(response["type"], "control_response");
    assert_eq!(response["response"]["request_id"], "provider-request-1");
    assert_eq!(response["response"]["response"]["behavior"], "allow");
    assert!(
        response["response"]["response"]
            .get("updatedPermissions")
            .is_none()
    );
}

#[tokio::test]
async fn provider_native_permission_cards_are_denied_automatically() {
    let permission = json!({
        "type": "control_request",
        "request_id": "provider-request-2",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "InteractiveTool",
            "tool_use_id": "tool-2",
            "input": {},
            "requires_user_interaction": true
        }
    })
    .to_string();
    let (backend, session) = launch_with_lines([init_line(&[]), permission]).await;
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Error { .. })
    ));
    let writes = backend.writes(&process_id()).await.unwrap();
    let response: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
    assert_eq!(response["response"]["response"]["behavior"], "deny");
}

#[tokio::test]
async fn interrupt_uses_advertised_queued_cancellation() {
    let (backend, session) = launch_with_lines([init_line(&[
        "interrupt_receipt_v1",
        "interrupt_cancel_queued_v1",
    ])])
    .await;
    session.next_event().await.unwrap();
    session.send(HarnessCommand::Interrupt).await.unwrap();
    let writes = backend.writes(&process_id()).await.unwrap();
    let request: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
    assert_eq!(request["request"]["subtype"], "interrupt");
    assert_eq!(request["request"]["cancel_queued"], true);
}

#[tokio::test]
async fn termination_is_idempotent_and_closes_the_session() {
    let (backend, session) = launch_with_lines([init_line(&[])]).await;
    session.ensure_terminated().await.unwrap();
    session.ensure_terminated().await.unwrap();
    assert_eq!(
        backend.signals(&process_id()).await.unwrap(),
        [ProcessSignal::Terminate]
    );
    assert!(
        session
            .send(HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: "too late".to_owned(),
            })
            .await
            .is_err()
    );
}

#[tokio::test]
async fn malformed_and_oversized_stdout_fail_closed() {
    let malformed = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["{not-json"])],
    ));
    let session = ClaudeDriver::default()
        .launch(malformed, local_context())
        .await
        .unwrap();
    assert!(session.next_event().await.is_err());

    let oversized = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(["x".repeat(1_025)])],
    ));
    let driver = ClaudeDriver::new(ClaudeDriverConfig {
        max_line_bytes: 1_024,
        ..ClaudeDriverConfig::default()
    })
    .unwrap();
    let session = driver.launch(oversized, local_context()).await.unwrap();
    assert!(session.next_event().await.is_err());
}

#[tokio::test]
async fn session_messages_cannot_switch_provider_sessions() {
    let changed_session = json!({
        "type": "assistant",
        "session_id": "550e8400-e29b-41d4-a716-446655440001",
        "message": {"content": [{"type": "text", "text": "wrong session"}]}
    })
    .to_string();
    let (_, session) = launch_with_lines([init_line(&[]), changed_session]).await;
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    assert!(session.next_event().await.is_err());
}

#[tokio::test]
async fn result_uuid_must_match_a_pending_turn_when_present() {
    let turn_id = TurnId::new();
    let unrelated = json!({
        "type": "result",
        "subtype": "success",
        "session_id": PROVIDER_SESSION_ID,
        "is_error": false,
        "result": "unrelated",
        "user_message_uuid": "550e8400-e29b-41d4-a716-446655440001",
        "errors": []
    })
    .to_string();
    let matching = json!({
        "type": "result",
        "subtype": "success",
        "session_id": PROVIDER_SESSION_ID,
        "is_error": false,
        "result": "complete",
        "user_message_uuid": turn_id.to_string(),
        "errors": []
    })
    .to_string();
    let (_, session) = launch_with_lines([init_line(&[]), unrelated, matching]).await;
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "run".to_owned(),
        })
        .await
        .unwrap();
    session.next_event().await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Opaque { ref provider_type, .. }) if provider_type == "result"
    ));
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::UsageObserved { observation, .. })
        if observation.tokens.input.is_none() && observation.tokens.output.is_none())
    );
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted { turn_id: completed, .. }) if completed == turn_id
    ));
}

async fn launch_with_lines(
    lines: impl IntoIterator<Item = String>,
) -> (Arc<ScriptedBackend>, Arc<dyn orch_driver::HarnessSession>) {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(lines)],
    ));
    let session = ClaudeDriver::default()
        .launch(backend.clone(), local_context())
        .await
        .unwrap();
    (backend, session)
}

async fn collect_events(
    session: &Arc<dyn orch_driver::HarnessSession>,
    limit: usize,
) -> Vec<HarnessEvent> {
    let mut events = Vec::new();
    while events.len() < limit {
        let Some(event) = session.next_event().await.unwrap() else {
            break;
        };
        events.push(event);
    }
    events
}

fn local_context() -> DriverLaunchContext {
    DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Claude,
        workspace: "/tmp/workspace".into(),
        home: "/tmp/claude-home".into(),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options: HarnessOptions::default(),
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    }
}

fn init_line(capabilities: &[&str]) -> String {
    json!({
        "type": "system",
        "subtype": "init",
        "session_id": PROVIDER_SESSION_ID,
        "claude_code_version": "2.1.227",
        "model": "claude-sonnet-5",
        "capabilities": capabilities,
    })
    .to_string()
}

fn result_line(is_error: bool, subtype: &str, result: Option<&str>) -> String {
    json!({
        "type": "result",
        "subtype": subtype,
        "session_id": PROVIDER_SESSION_ID,
        "is_error": is_error,
        "result": result,
        "errors": [],
        "usage": {"input_tokens": 10, "output_tokens": 4},
    })
    .to_string()
}

fn process_id() -> RuntimeProcessId {
    RuntimeProcessId::parse("scripted:1").unwrap()
}

#[tokio::test]
async fn rich_image_only_message_uses_native_base64_content_block() {
    let backend = Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines([init_line(&[])])],
    ));
    let session = ClaudeDriver::default()
        .launch(backend.clone(), local_context())
        .await
        .unwrap();
    session.next_event().await.unwrap();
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
    let writes = backend.writes(&process_id()).await.unwrap();
    let value: Value = serde_json::from_slice(writes.last().unwrap()).unwrap();
    assert_eq!(
        value["message"]["content"],
        json!([{"type":"image","source":{"type":"base64","media_type":"image/png","data":"aW1hZ2U="}}])
    );
}

#[tokio::test]
async fn sequential_turns_keep_reading_after_result_with_its_own_uuid() {
    let reply = |text: &str| {
        json!({
            "type": "stream_event", "session_id": PROVIDER_SESSION_ID,
            "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": text}}
        })
        .to_string()
    };
    let result = || {
        json!({
            "type": "result", "subtype": "success", "session_id": PROVIDER_SESSION_ID,
            "uuid": "550e8400-e29b-41d4-a716-446655440009", "is_error": false,
            "result": "complete", "usage": {"input_tokens": 10, "output_tokens": 4}
        })
        .to_string()
    };
    let message_delta = || {
        json!({
        "type": "stream_event", "session_id": PROVIDER_SESSION_ID,
        "event": {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null},
                  "usage": {"output_tokens": 4}}
    }).to_string()
    };
    let (backend, session) = launch_with_lines([
        init_line(&[]),
        reply("first reply"),
        message_delta(),
        result(),
        reply("second reply"),
        message_delta(),
        result(),
    ])
    .await;
    for text in ["first reply", "second reply"] {
        let turn_id = TurnId::new();
        session
            .send(HarnessCommand::SendMessage {
                turn_id,
                text: text.into(),
            })
            .await
            .unwrap();
        let mut received_text = false;
        loop {
            match session
                .next_event()
                .await
                .unwrap()
                .expect("turn must complete before EOF")
            {
                HarnessEvent::TextDelta {
                    turn_id: observed,
                    text: observed_text,
                } => {
                    assert_eq!(observed, turn_id);
                    assert_eq!(observed_text, text);
                    received_text = true;
                }
                HarnessEvent::TurnCompleted {
                    turn_id: observed,
                    is_success,
                    ..
                } => {
                    assert_eq!(observed, turn_id);
                    assert!(is_success && received_text);
                    break;
                }
                _ => {}
            }
        }
    }
    let writes = backend.writes(&process_id()).await.unwrap();
    let messages = writes
        .iter()
        .map(|bytes| serde_json::from_slice::<Value>(bytes).unwrap())
        .filter(|message| message["type"] == "user")
        .collect::<Vec<_>>();
    assert_eq!(messages.len(), 2);
    assert_ne!(messages[0]["uuid"], messages[1]["uuid"]);
}

#[tokio::test]
async fn subscription_usage_preserves_provider_windows_without_inventing_missing_counters() {
    let rate_limit = |info: Value| {
        json!({
            "type":"rate_limit_event", "session_id":PROVIDER_SESSION_ID, "rate_limit_info":info
        })
        .to_string()
    };
    let (_, session) = launch_with_lines([
        init_line(&[]),
        rate_limit(json!({"status":"allowed_warning", "rateLimitType":"five_hour", "utilization":0.7425, "resetsAt":1_800_000_000})),
        rate_limit(json!({"status":"allowed", "rateLimitType":"seven_day"})),
    ]).await;
    session.next_event().await.unwrap();
    let Some(HarnessEvent::AccountUsageObserved { observation }) =
        session.next_event().await.unwrap()
    else {
        panic!("subscription observation missing")
    };
    assert_eq!(
        observation.account_ref,
        format!("claude-session:{PROVIDER_SESSION_ID}")
    );
    let window = &observation.windows[0];
    assert_eq!(window.name, "five_hour");
    assert_eq!(window.unit, "basis_points");
    assert_eq!(
        (window.allowance, window.used, window.remaining),
        (Some(10000), Some(7425), Some(2575))
    );
    assert_eq!(window.resets_at_unix_ms, Some(1_800_000_000_000));
    let Some(HarnessEvent::AccountUsageObserved { observation }) =
        session.next_event().await.unwrap()
    else {
        panic!("subscription observation missing")
    };
    let window = &observation.windows[0];
    assert_eq!(window.name, "seven_day");
    assert_eq!(
        (window.allowance, window.used, window.remaining),
        (None, None, None)
    );
    assert_eq!(window.resets_at_unix_ms, None);
}

#[tokio::test]
async fn subscription_usage_rejects_invalid_utilization_and_foreign_session() {
    for (session_id, utilization) in [
        (PROVIDER_SESSION_ID, -0.1),
        (PROVIDER_SESSION_ID, 1.1),
        ("550e8400-e29b-41d4-a716-446655440099", 0.5),
    ] {
        let line = json!({"type":"rate_limit_event", "session_id":session_id,
            "rate_limit_info":{"status":"allowed", "utilization":utilization}})
        .to_string();
        let (_, session) = launch_with_lines([init_line(&[]), line]).await;
        session.next_event().await.unwrap();
        assert!(session.next_event().await.is_err());
    }
}

#[tokio::test]
async fn thinking_summary_and_subscription_tokens_remain_distinct() {
    let (_, session) = launch_with_lines([
        init_line(&[]),
        json!({"type":"stream_event", "session_id":PROVIDER_SESSION_ID,
            "event":{"type":"content_block_delta", "delta":{"type":"thinking_delta", "thinking":"Considering the request"}}}).to_string(),
        json!({"type":"assistant", "session_id":PROVIDER_SESSION_ID,
            "message":{"content":[{"type":"thinking", "thinking":"Considering the request", "signature":"opaque"}]}}).to_string(),
        json!({"type":"result", "subtype":"success", "session_id":PROVIDER_SESSION_ID, "is_error":false,
            "result":"Completed the requested change", "usage":{"input_tokens":5,"output_tokens":7,
            "cache_read_input_tokens":100,"cache_creation_input_tokens":20}, "total_cost_usd":0.04}).to_string(),
    ]).await;
    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "work".into(),
        })
        .await
        .unwrap();
    let events = collect_events(&session, 6).await;
    let thinking = events
        .iter()
        .filter_map(|event| match event {
            HarnessEvent::ReasoningDelta { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(thinking, ["Considering the request"]);
    let observation = events
        .iter()
        .find_map(|event| match event {
            HarnessEvent::UsageObserved { observation, .. } => Some(observation),
            _ => None,
        })
        .unwrap();
    assert_eq!(observation.tokens.input, Some(5));
    assert_eq!(observation.tokens.output, Some(7));
    assert_eq!(observation.tokens.cache_read, Some(100));
    assert_eq!(observation.tokens.cache_write, Some(20));
    assert!(!observation.tokens.is_cache_included_in_input);
    assert_eq!(observation.tokens.reasoning, None);
    assert!(events.iter().any(
        |event| matches!(event, HarnessEvent::TurnCompleted { summary: Some(summary), .. }
        if summary == "Completed the requested change")
    ));
}

#[tokio::test]
async fn failed_turn_preserves_actionable_details_without_duplicate_generic_error() {
    let auth_summary = "Failed to authenticate: OAuth session expired and could not be refreshed";
    for (summary, errors, expected_error) in [
        (auth_summary, vec![], None),
        (auth_summary, vec![auth_summary], None),
        (
            auth_summary,
            vec!["Refresh service unavailable"],
            Some("Refresh service unavailable"),
        ),
        (
            " ",
            vec![" "],
            Some("Claude Code could not complete the turn"),
        ),
    ] {
        let (_, session) = launch_with_lines([
            init_line(&[]),
            json!({"type":"result", "subtype":"success", "session_id":PROVIDER_SESSION_ID,
                "is_error":true, "result":summary, "errors":errors, "usage":{}})
            .to_string(),
            json!({"type":"result", "subtype":"success", "session_id":PROVIDER_SESSION_ID,
                "is_error":false, "result":"A later request completed", "usage":{}})
            .to_string(),
        ])
        .await;
        let turn_id = TurnId::new();
        session
            .send(HarnessCommand::SendMessage {
                turn_id,
                text: "First request".into(),
            })
            .await
            .unwrap();
        let mut failures = Vec::new();
        loop {
            let event = session.next_event().await.unwrap().unwrap();
            match event {
                HarnessEvent::Error { message, .. } => failures.push(message),
                HarnessEvent::TurnCompleted {
                    turn_id: completed,
                    is_success,
                    summary: actual,
                } => {
                    assert_eq!(completed, turn_id);
                    assert!(!is_success);
                    assert_eq!(
                        actual.as_deref(),
                        (!summary.trim().is_empty()).then_some(summary)
                    );
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(
            failures,
            expected_error
                .into_iter()
                .map(str::to_owned)
                .collect::<Vec<_>>()
        );
        let next_turn = TurnId::new();
        session
            .send(HarnessCommand::SendMessage {
                turn_id: next_turn,
                text: "Another request".into(),
            })
            .await
            .unwrap();
        assert!(matches!(
            session.next_event().await.unwrap(),
            Some(HarnessEvent::UsageObserved { .. })
        ));
        assert!(
            matches!(session.next_event().await.unwrap(), Some(HarnessEvent::TurnCompleted { turn_id:completed, is_success:true, .. }) if completed == next_turn)
        );
    }
}

#[test]
fn claude_mcp_bridge_keeps_strict_flag_and_zero_secrets_in_argv() {
    let disabled = crate::launch::build_launch_spec(
        &local_context(),
        BackendKind::Local,
        &ClaudeDriverConfig::default(),
    )
    .unwrap();
    assert!(
        disabled
            .arguments
            .contains(&"--strict-mcp-config".to_owned())
    );
    assert!(
        disabled
            .arguments
            .contains(&"--mcp-config={\"mcpServers\":{}}".to_owned())
    );

    let mut ctx = local_context();
    let secret = "deadbeef".repeat(8);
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
    let enabled =
        crate::launch::build_launch_spec(&ctx, BackendKind::Local, &ClaudeDriverConfig::default())
            .unwrap();
    assert!(
        enabled
            .arguments
            .contains(&"--strict-mcp-config".to_owned())
    );
    assert!(
        enabled
            .arguments
            .iter()
            .any(|a| a.starts_with("--mcp-config=")
                && a.contains("\"mochiba\"")
                && a.contains("mcp-bridge"))
    );
    assert!(!enabled.arguments.iter().any(|a| a.contains(&secret)));
    assert!(
        enabled
            .environment
            .iter()
            .any(|(k, v)| k == "MOCHIBA_MCP_TOKEN" && v.is_secret())
    );
}

#[test]
fn claude_injects_external_mcp_servers_without_leaking_secrets_in_argv() {
    let mut ctx = local_context();
    let secret = "super-secret-gh-token";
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
            timeout_seconds: 30,
        });
    let spec =
        crate::launch::build_launch_spec(&ctx, BackendKind::Local, &ClaudeDriverConfig::default())
            .unwrap();
    assert!(spec.arguments.contains(&"--strict-mcp-config".to_owned()));
    assert!(spec.arguments.iter().any(|a| {
        a.starts_with("--mcp-config=") && a.contains("\"git-mcp\"") && a.contains("--stdio-proxy")
    }));
    assert!(!spec.arguments.iter().any(|a| a.contains(secret)));
    assert!(
        spec.environment
            .iter()
            .any(|(k, v)| k == "MOCHIBA_EXT_MCP_SECRET_0_0" && v.is_secret())
    );
}
