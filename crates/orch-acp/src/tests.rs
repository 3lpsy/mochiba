use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use gatehouse_wire::{
    ApprovalDecision, ApprovalPolicy, ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind,
    HarnessOptions, ProviderSessionId, SessionId, SessionIdentity, TurnId, UsageSource,
};
use orch_driver::{
    DriverLaunchContext, ExternalMcpInjection, HarnessDriver, McpBridgeInjection,
    McpBridgeTransport, ProbeRequest,
};
use orch_runtime::{BackendKind, EnvironmentValue, RuntimeProcessId};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::{AcpAgentSpec, AcpDriver, AcpDriverConfig};

fn initialized() -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": {
            "protocolVersion": 1,
            "agentInfo": { "name": "cursor-acp", "version": "1.2.3" },
            "agentCapabilities": {
                "loadSession": true,
                "promptCapabilities": { "image": true }
            }
        }
    })
}

fn started(id: i64) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "sessionId": "acp-sess-1",
            "models": {
                "currentModelId": "sonnet-4",
                "availableModels": [
                    { "modelId": "sonnet-4" },
                    { "modelId": "opus-4" }
                ]
            },
            "modes": {
                "currentModeId": "default",
                "availableModes": [
                    { "id": "default" },
                    { "id": "plan" }
                ]
            }
        }
    })
}

fn permission(id: &str, session: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "session/request_permission",
        "params": {
            "sessionId": session,
            "toolCall": { "title": "Run cargo test" },
            "options": [
                { "optionId": "once", "kind": "allow_once" },
                { "optionId": "always", "kind": "allow_always" },
                { "optionId": "no", "kind": "reject_once" }
            ]
        }
    })
}

fn sample_driver() -> AcpDriver {
    let mut agents = BTreeMap::new();
    agents.insert(
        "cursor".into(),
        AcpAgentSpec {
            id: "cursor".into(),
            label: "Cursor Agent".into(),
            executable: "/usr/local/bin/cursor-agent".into(),
            args: vec!["--acp".into()],
            startup_timeout: Duration::from_secs(10),
            add_dir_flag: Some("--add-dir".into()),
        },
    );
    AcpDriver::new(AcpDriverConfig {
        agents,
        termination_grace: Duration::from_secs(1),
    })
    .unwrap()
}

fn context(dir: &TempDir) -> DriverLaunchContext {
    let options = HarnessOptions {
        acp_agent_id: Some("cursor".into()),
        ..Default::default()
    };
    DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Acp,
        workspace: dir.path().to_owned(),
        home: dir.path().to_owned(),
        execution: ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        },
        options,
        resume_provider_session_id: None,
        mcp_bridge: None,
        staged_workspace: None,
        external_mcp_servers: Vec::new(),
    }
}

fn scripted(lines: &[Value]) -> Arc<ScriptedBackend> {
    Arc::new(ScriptedBackend::new(
        BackendKind::Local,
        [ProcessScript::stdout_lines(
            lines.iter().map(Value::to_string),
        )],
    ))
}

async fn writes(backend: &ScriptedBackend) -> Vec<Value> {
    backend
        .writes(&RuntimeProcessId::parse("scripted:1").unwrap())
        .await
        .unwrap()
        .iter()
        .map(|bytes| serde_json::from_slice(bytes).unwrap())
        .collect()
}

#[tokio::test]
async fn probe_agent_initializes_and_reports_version_and_capabilities() {
    let backend = scripted(&[initialized()]);
    let report = sample_driver()
        .probe_agent(
            "cursor",
            backend.clone(),
            ProbeRequest {
                execution: ExecutionTarget::Local {
                    identity: SessionIdentity::Daemon,
                },
                timeout: Duration::from_secs(5),
            },
        )
        .await
        .unwrap();
    assert_eq!(report.harness, HarnessKind::Acp);
    assert_eq!(report.version.as_deref(), Some("1.2.3"));
    assert!(report.capabilities.is_resume_supported);
    assert_eq!(backend.specs().await.len(), 1);
}

#[tokio::test]
async fn launch_rejects_unknown_agent_and_disallowed_approval_policies() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[initialized(), started(2)]);

    let mut unknown = context(&dir);
    unknown.options.acp_agent_id = Some("nonexistent".into());
    assert!(
        sample_driver()
            .launch(backend.clone(), unknown)
            .await
            .is_err()
    );

    let mut auto = context(&dir);
    auto.options.approval_policy = ApprovalPolicy::Auto;
    assert!(sample_driver().launch(backend.clone(), auto).await.is_err());

    let mut ungranted_full = context(&dir);
    ungranted_full.options.approval_policy = ApprovalPolicy::FullAccess;
    assert!(
        sample_driver()
            .launch(backend, ungranted_full)
            .await
            .is_err()
    );
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn full_session_round_trip_injects_mcp_servers_and_emits_acp_usage() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[
        initialized(),
        started(2),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":"Thinking..."}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"tool_call","toolCallId":"tc-1","title":"git_status"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"tool_call_update","toolCallId":"tc-1","status":"completed"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"plan","entries":[{"content":"Step one"}]}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"acp-sess-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"All clean."}}}}),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn","usage":{"inputTokens":120,"outputTokens":45}}}),
    ]);

    let mut ctx = context(&dir);
    ctx.mcp_bridge = Some(McpBridgeInjection {
        transport: McpBridgeTransport::Stdio {
            command: "/usr/bin/gatehouse".into(),
            args: vec!["mcp-bridge".into()],
        },
        env_vars: Vec::new(),
        mcp_ca_pem: None,
        http_bearer_secret: None,
    });
    ctx.external_mcp_servers.push(ExternalMcpInjection {
        id: "git-mcp".into(),
        transport: McpBridgeTransport::Stdio {
            command: "/usr/bin/gatehouse".into(),
            args: vec![
                "mcp-bridge".into(),
                "--stdio-proxy".into(),
                "--config-env".into(),
                "MOCHIBA_EXT_MCP_CFG_0".into(),
            ],
        },
        env_vars: vec![(
            "MOCHIBA_EXT_MCP_CFG_0".into(),
            EnvironmentValue::Plain("{\"server_id\":\"git-mcp\"}".into()),
        )],
        timeout_seconds: 30,
    });

    let session = sample_driver().launch(backend.clone(), ctx).await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ModelsAvailable { .. })
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ModelChanged { .. })
    ));

    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "Check status".into(),
        })
        .await
        .unwrap();

    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ReasoningDelta { text, .. }) if text == "Thinking..."
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ToolStarted { tool_id, name, .. }) if tool_id == "tc-1" && name == "git_status"
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ToolCompleted { tool_id, is_success: true, .. }) if tool_id == "tc-1"
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::PlanProposed { text, .. }) if text.contains("Step one")
    ));
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TextDelta { text, .. }) if text == "All clean."
    ));
    match session.next_event().await.unwrap() {
        Some(HarnessEvent::UsageObserved { observation, .. }) => {
            assert_eq!(observation.source, UsageSource::Acp);
            assert!(observation.is_final);
            assert_eq!(observation.tokens.input, Some(120));
            assert_eq!(observation.tokens.output, Some(45));
        }
        other => panic!("expected UsageObserved, got {other:?}"),
    }
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        })
    ));

    let sent = writes(&backend).await;
    let session_new = sent
        .iter()
        .find(|v| v["method"] == "session/new")
        .expect("session/new sent");
    let mcp_names: Vec<&str> = session_new["params"]["mcpServers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(mcp_names, vec!["mochiba", "git-mcp"]);
}

#[tokio::test]
async fn permissions_support_allow_session_interrupt_cancel_and_controls() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[
        initialized(),
        started(2),
        permission("perm-1", "acp-sess-1"),
        permission("perm-2", "acp-sess-1"),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"cancelled"}}),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        json!({"jsonrpc":"2.0","id":8,"result":{}}),
    ]);
    let session = sample_driver()
        .launch(backend.clone(), context(&dir))
        .await
        .unwrap();
    // Drain Ready, ModelsAvailable, ModelChanged.
    for _ in 0..3 {
        let _ = session.next_event().await.unwrap();
    }
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Run tests".into(),
        })
        .await
        .unwrap();

    // First permission: AllowSession selects allow_always ("always").
    let Some(HarnessEvent::ApprovalRequested { request_id, .. }) =
        session.next_event().await.unwrap()
    else {
        panic!("expected first approval");
    };
    session
        .send(HarnessCommand::RespondApproval {
            request_id,
            decision: ApprovalDecision::AllowSession,
        })
        .await
        .unwrap();

    // Second permission: Interrupt cancels pending permissions and sends session/cancel.
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ApprovalRequested { .. })
    ));
    session.send(HarnessCommand::Interrupt).await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: false,
            ..
        })
    ));

    // Model and plan mode controls when idle.
    session
        .send(HarnessCommand::SelectModel {
            model: "opus-4".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::ModelChanged { model }) if model == "opus-4"
    ));

    session
        .send(HarnessCommand::SetPlanMode { enabled: true })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::PlanModeChanged { enabled: true })
    ));

    session.send(HarnessCommand::Terminate).await.unwrap();

    let sent = writes(&backend).await;
    assert!(
        sent.iter()
            .any(|v| { v["id"] == "perm-1" && v["result"]["outcome"]["optionId"] == "always" })
    );
    assert!(sent.iter().any(|v| v["method"] == "session/cancel"));
    assert!(
        sent.iter()
            .any(|v| { v["id"] == "perm-2" && v["result"]["outcome"]["outcome"] == "cancelled" })
    );
}

#[tokio::test]
async fn resume_and_full_access_auto_approve_work() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[
        initialized(),
        started(2),
        permission("perm-auto", "acp-sess-1"),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn"}}),
    ]);
    let mut ctx = context(&dir);
    ctx.resume_provider_session_id = Some(ProviderSessionId::parse("acp-sess-1").unwrap());
    ctx.options.approval_policy = ApprovalPolicy::FullAccess;
    ctx.options.allowed_approval_policies = BTreeSet::from([ApprovalPolicy::FullAccess]);
    let session = sample_driver().launch(backend.clone(), ctx).await.unwrap();
    for _ in 0..3 {
        let _ = session.next_event().await.unwrap();
    }
    session
        .send(HarnessCommand::SendMessage {
            turn_id: TurnId::new(),
            text: "Continue".into(),
        })
        .await
        .unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        })
    ));
    let sent = writes(&backend).await;
    assert!(sent.iter().any(|v| v["method"] == "session/load"));
    assert!(
        sent.iter()
            .any(|v| { v["id"] == "perm-auto" && v["result"]["outcome"]["optionId"] == "once" })
    );
}
