use crate::AntigravityDriver;
use gatehouse_wire::{
    ApprovalDecision, ApprovalPolicy, ExecutionTarget, HarnessCommand, HarnessEvent, HarnessKind,
    HarnessOptions, ProviderSessionId, SessionId, SessionIdentity, TurnId,
};
use orch_driver::{DriverLaunchContext, HarnessDriver, HarnessSession};
use orch_runtime::{BackendKind, RuntimeProcessId};
use orch_testkit::{ProcessScript, ScriptedBackend};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tempfile::TempDir;

fn initialized() -> Value {
    json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true}},"authMethods":[{"id":"gemini-api-key"}]}})
}

fn started(id: i64) -> Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"sessionId":"thread-1"}})
}

fn permission(id: &str, session: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":"session/request_permission","params":{
        "sessionId":session,"toolCall":{"title":"Replace README"},
        "options":[{"optionId":"once","kind":"allow_once"},{"optionId":"no","kind":"reject_once"},{"optionId":"forever","kind":"allow_always"}]
    }})
}

fn context(dir: &TempDir) -> DriverLaunchContext {
    DriverLaunchContext {
        session_id: SessionId::new(),
        harness: HarnessKind::Antigravity,
        workspace: dir.path().to_owned(),
        home: dir.path().to_owned(),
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

fn driver() -> AntigravityDriver {
    AntigravityDriver::new("agy".into(), Duration::from_secs(1)).unwrap()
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

async fn begin(session: &dyn HarnessSession) -> TurnId {
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::Ready { .. })
    ));
    let turn_id = TurnId::new();
    session
        .send(HarnessCommand::SendMessage {
            turn_id,
            text: "Review the readme".into(),
        })
        .await
        .unwrap();
    turn_id
}

#[tokio::test]
async fn denies_tool_then_streams_the_matching_turn() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[
        initialized(),
        started(2),
        permission("tool-1", "thread-1"),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thread-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"No edit made."}}}}),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn"}}),
    ]);
    let session = driver()
        .launch(backend.clone(), context(&dir))
        .await
        .unwrap();
    let turn = begin(session.as_ref()).await;
    let Some(HarnessEvent::ApprovalRequested {
        request_id,
        turn_id,
        ..
    }) = session.next_event().await.unwrap()
    else {
        panic!("missing permission");
    };
    assert_eq!(turn_id, Some(turn));
    session
        .send(HarnessCommand::RespondApproval {
            request_id,
            decision: ApprovalDecision::Deny,
        })
        .await
        .unwrap();
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::TextDelta { turn_id, text }) if turn_id == turn && text == "No edit made.")
    );
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::TurnCompleted { turn_id, is_success:true, .. }) if turn_id == turn)
    );
    assert!(
        session
            .send(HarnessCommand::RespondApproval {
                request_id,
                decision: ApprovalDecision::Deny
            })
            .await
            .is_err()
    );
    let sent = writes(&backend).await;
    assert_eq!(sent[0]["params"]["clientCapabilities"], json!({}));
    assert_eq!(sent[2]["method"], "session/prompt");
    assert_eq!(
        sent[3],
        json!({"jsonrpc":"2.0","id":"tool-1","result":{"outcome":{"outcome":"selected","optionId":"no"}}})
    );
    assert_eq!(
        backend.specs().await[0].arguments,
        ["acp", "--sandbox", "--disable-telemetry"]
    );
}

#[tokio::test]
async fn ignores_foreign_permissions_and_rejects_host_calls() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(&dir);
    ctx.options.approval_policy = ApprovalPolicy::Never;
    let backend = scripted(&[
        initialized(),
        started(2),
        permission("foreign", "thread-2"),
        permission("own", "thread-1"),
        json!({"jsonrpc":"2.0","id":"fs","method":"fs/read_text_file","params":{"sessionId":"thread-1","path":"/etc/passwd"}}),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"cancelled"}}),
    ]);
    let session = driver().launch(backend.clone(), ctx).await.unwrap();
    begin(session.as_ref()).await;
    session.send(HarnessCommand::Interrupt).await.unwrap();
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: false,
            ..
        })
    ));
    let sent = writes(&backend).await;
    assert_eq!(sent[3]["method"], "session/cancel");
    assert_eq!(sent[4]["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(sent[5]["result"]["outcome"]["outcome"], "cancelled");
    assert_eq!(sent[6]["error"]["code"], -32601);
}

#[tokio::test]
async fn authenticates_then_selects_account_advertised_model() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(&dir);
    ctx.options.model = Some("deep".into());
    let backend = scripted(&[
        initialized(),
        json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"Authentication required"}}),
        json!({"jsonrpc":"2.0","id":3,"result":{}}),
        json!({"jsonrpc":"2.0","id":4,"result":{"sessionId":"thread-1","configOptions":[{"category":"model","id":"model","type":"select","currentValue":"fast","options":[{"value":"fast"},{"value":"deep"}]}]}}),
        json!({"jsonrpc":"2.0","id":5,"result":{}}),
    ]);
    let session = driver().launch(backend.clone(), ctx).await.unwrap();
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::Ready{capabilities,..}) if capabilities.models == ["fast","deep"])
    );
    let sent = writes(&backend).await;
    assert_eq!(sent[2]["params"], json!({"methodId":"gemini-api-key"}));
    assert_eq!(sent[4]["method"], "session/set_config_option");
    assert_eq!(sent[4]["params"]["value"], "deep");
}

#[tokio::test]
async fn refuses_to_resume_a_different_provider_thread() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(&dir);
    ctx.resume_provider_session_id = Some(ProviderSessionId::parse("expected").unwrap());
    let backend = scripted(&[initialized(), started(2)]);
    assert!(
        driver()
            .launch(backend, ctx)
            .await
            .err()
            .unwrap()
            .to_string()
            .contains("different provider session")
    );
}

#[tokio::test]
async fn full_access_needs_a_grant_and_never_selects_a_persistent_permission() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(&dir);
    ctx.options.approval_policy = ApprovalPolicy::FullAccess;
    let backend = scripted(&[
        initialized(),
        started(2),
        permission("write", "thread-1"),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn"}}),
    ]);
    assert!(driver().launch(backend.clone(), ctx.clone()).await.is_err());
    assert_eq!(backend.specs().await.len(), 0);
    ctx.options
        .allowed_approval_policies
        .insert(ApprovalPolicy::FullAccess);
    let session = driver().launch(backend.clone(), ctx).await.unwrap();
    begin(session.as_ref()).await;
    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        })
    ));
    assert_eq!(
        writes(&backend).await[3]["result"]["outcome"]["optionId"],
        "once"
    );
}

#[tokio::test]
async fn negotiates_plan_on_resume_and_confirms_controls_before_another_turn() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(&dir);
    ctx.resume_provider_session_id = Some(ProviderSessionId::parse("fixture-plan").unwrap());
    ctx.options.is_plan_requested = true;
    let modes =
        json!({"currentModeId":"default","availableModes":[{"id":"default"},{"id":"plan"}]});
    let backend = scripted(&[
        initialized(),
        json!({"jsonrpc":"2.0","id":2,"result":{"modes":modes}}),
        json!({"jsonrpc":"2.0","id":0,"result":{}}),
        json!({"jsonrpc":"2.0","id":6,"error":{"code":-32602,"message":"fixture rejection"}}),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
    ]);
    let session = driver().launch(backend.clone(), ctx).await.unwrap();
    assert!(
        matches!(session.next_event().await.unwrap(), Some(HarnessEvent::Ready {capabilities,..}) if capabilities.planning_method.is_some())
    );
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::PlanModeChanged { enabled: true })
    );
    session
        .send(HarnessCommand::SetPlanMode { enabled: false })
        .await
        .unwrap();
    assert!(
        session
            .send(HarnessCommand::SendMessage {
                turn_id: TurnId::new(),
                text: "Wait".into()
            })
            .await
            .is_err()
    );
    assert!(
        matches!(session.next_event().await.unwrap(),Some(HarnessEvent::Error{code,..}) if code=="controls_rejected")
    );
    session
        .send(HarnessCommand::SetPlanMode { enabled: false })
        .await
        .unwrap();
    assert_eq!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::PlanModeChanged { enabled: false })
    );
    let sent = writes(&backend).await;
    assert_eq!(sent[1]["method"], "session/load");
    assert_eq!(sent[2]["method"], "session/set_mode");
    assert_eq!(
        sent[2]["params"],
        json!({"sessionId":"fixture-plan","modeId":"plan"})
    );
    assert_eq!(sent[4]["params"]["modeId"], "default");
}

#[tokio::test]
async fn refuses_requested_plan_if_the_agent_does_not_offer_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut ctx = context(&dir);
    ctx.options.is_plan_requested = true;
    let backend = scripted(&[initialized(), started(2)]);
    assert!(matches!(
        driver().launch(backend, ctx).await,
        Err(orch_driver::DriverError::Unsupported {
            operation: "plan mode",
            ..
        })
    ));
}

#[tokio::test]
async fn emits_normalized_usage_for_acp_updates_and_prompt_results() {
    use gatehouse_wire::{CounterMode, UsageSource};
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[
        initialized(),
        started(2),
        // Context-only usage_update with no token counts must not fabricate zero counts.
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thread-1","update":{"sessionUpdate":"usage_update","used":4000,"size":128_000}}}),
        // Interim usage_update with partial token counters.
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"thread-1","update":{"sessionUpdate":"usage_update","usage":{"inputTokens":1200,"cachedReadTokens":300}}}}),
        // Final prompt result with ACP usage counters.
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn","usage":{"inputTokens":1500,"outputTokens":420,"cachedReadTokens":300,"thoughtTokens":80}}}),
    ]);
    let session = driver()
        .launch(backend.clone(), context(&dir))
        .await
        .unwrap();
    let turn = begin(session.as_ref()).await;

    let Some(HarnessEvent::UsageObserved {
        turn_id,
        observation,
    }) = session.next_event().await.unwrap()
    else {
        panic!("expected interim UsageObserved");
    };
    assert_eq!(turn_id, turn);
    assert_eq!(observation.source, UsageSource::Antigravity);
    assert_eq!(observation.mode, CounterMode::Cumulative);
    assert!(!observation.is_final);
    assert_eq!(observation.tokens.input, Some(1200));
    assert_eq!(observation.tokens.output, None);
    assert_eq!(observation.tokens.cache_read, Some(300));

    let Some(HarnessEvent::UsageObserved {
        turn_id,
        observation,
    }) = session.next_event().await.unwrap()
    else {
        panic!("expected final UsageObserved");
    };
    assert_eq!(turn_id, turn);
    assert!(observation.is_final);
    assert_eq!(observation.epoch, "thread-1");
    assert_eq!(observation.scope_id, turn.to_string());
    assert_eq!(observation.tokens.input, Some(1500));
    assert_eq!(observation.tokens.output, Some(420));
    assert_eq!(observation.tokens.cache_read, Some(300));
    assert_eq!(observation.tokens.reasoning, Some(80));
    assert!(!observation.tokens.is_cache_included_in_input);
    assert!(!observation.tokens.is_reasoning_included_in_output);

    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            turn_id,
            is_success: true,
            ..
        }) if turn_id == turn
    ));
}

#[tokio::test]
async fn emits_gemini_usage_metadata_with_cache_inclusion_and_skips_when_absent() {
    use gatehouse_wire::UsageSource;
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[
        initialized(),
        started(2),
        json!({"jsonrpc":"2.0","id":6,"result":{"stopReason":"end_turn","usageMetadata":{"promptTokenCount":900,"cachedContentTokenCount":400,"candidatesTokenCount":150,"thoughtsTokenCount":50}}}),
    ]);
    let session = driver()
        .launch(backend.clone(), context(&dir))
        .await
        .unwrap();
    let turn = begin(session.as_ref()).await;

    let Some(HarnessEvent::UsageObserved {
        turn_id,
        observation,
    }) = session.next_event().await.unwrap()
    else {
        panic!("expected Gemini usageMetadata observation");
    };
    assert_eq!(turn_id, turn);
    assert_eq!(observation.source, UsageSource::Antigravity);
    assert!(observation.is_final);
    assert_eq!(observation.tokens.input, Some(900));
    assert_eq!(observation.tokens.cache_read, Some(400));
    assert_eq!(observation.tokens.output, Some(150));
    assert_eq!(observation.tokens.reasoning, Some(50));
    assert!(observation.tokens.is_cache_included_in_input);
    assert!(!observation.tokens.is_reasoning_included_in_output);

    assert!(matches!(
        session.next_event().await.unwrap(),
        Some(HarnessEvent::TurnCompleted {
            is_success: true,
            ..
        })
    ));
}

#[tokio::test]
async fn antigravity_sends_typed_acp_mcp_server_when_enabled() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[initialized(), started(2)]);
    let mut ctx = context(&dir);
    ctx.mcp_bridge = Some(orch_driver::McpBridgeInjection {
        transport: orch_driver::McpBridgeTransport::Stdio {
            command: "gatehouse".into(),
            args: vec!["mcp-bridge".into()],
        },
        env_vars: vec![(
            "MOCHIBA_MCP_TOKEN".into(),
            orch_runtime::EnvironmentValue::Secret(orch_runtime::SecretString::new("a".repeat(64))),
        )],
        mcp_ca_pem: None,
        http_bearer_secret: None,
    });
    let _session = driver().launch(backend.clone(), ctx).await.unwrap();
    let sent = writes(&backend).await;
    let new_req = sent.iter().find(|v| v["method"] == "session/new").unwrap();
    assert_eq!(new_req["params"]["mcpServers"][0]["name"], "mochiba");
    assert_eq!(new_req["params"]["mcpServers"][0]["type"], "stdio");
    assert_eq!(new_req["params"]["mcpServers"][0]["command"], "gatehouse");
}

#[tokio::test]
async fn antigravity_combines_mochiba_bridge_and_external_mcp_servers() {
    let dir = tempfile::tempdir().unwrap();
    let backend = scripted(&[initialized(), started(2)]);
    let mut ctx = context(&dir);
    ctx.mcp_bridge = Some(orch_driver::McpBridgeInjection {
        transport: orch_driver::McpBridgeTransport::Stdio {
            command: "gatehouse".into(),
            args: vec!["mcp-bridge".into()],
        },
        env_vars: Vec::new(),
        mcp_ca_pem: None,
        http_bearer_secret: None,
    });
    ctx.external_mcp_servers
        .push(orch_driver::ExternalMcpInjection {
            id: "git-mcp".into(),
            transport: orch_driver::McpBridgeTransport::Stdio {
                command: "gatehouse".into(),
                args: vec![
                    "mcp-bridge".into(),
                    "--stdio-proxy".into(),
                    "--config-env".into(),
                    "MOCHIBA_EXT_MCP_CFG_0".into(),
                ],
            },
            env_vars: Vec::new(),
            timeout_seconds: 30,
        });
    let _session = driver().launch(backend.clone(), ctx).await.unwrap();
    let sent = writes(&backend).await;
    let new_req = sent.iter().find(|v| v["method"] == "session/new").unwrap();
    assert_eq!(new_req["params"]["mcpServers"][0]["name"], "mochiba");
    assert_eq!(new_req["params"]["mcpServers"][1]["name"], "git-mcp");
    assert_eq!(new_req["params"]["mcpServers"][1]["type"], "stdio");
}
