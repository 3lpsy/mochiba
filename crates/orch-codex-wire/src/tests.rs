use gatehouse_wire::ApprovalDecision;
use serde_json::{Value, json};

use crate::{
    ApprovalPolicy, CodexNotification, IncomingMessage, InitializeParams, InteractionKind,
    ModelListParams, ModelListResponse, RpcId, RpcNotification, RpcRequest, SandboxMode,
    ThreadResponse, ThreadResumeParams, ThreadStartParams, TurnInterruptParams, TurnStartParams,
    WireError, approval_result, error_response, mcp_input_result, user_input_result,
};

#[test]
fn stable_lifecycle_requests_match_the_generated_schema() {
    let initialize = RpcRequest::new(
        "initialize",
        RpcId::Integer(1),
        InitializeParams::new("0.1.0").unwrap(),
    )
    .unwrap();
    assert_eq!(
        serde_json::to_value(initialize).unwrap(),
        json!({
            "method": "initialize",
            "id": 1,
            "params": {
                "clientInfo": {"name": "gatehouse", "title": "Gatehouse", "version": "0.1.0"},
                "capabilities": {
                    "experimentalApi": true,
                    "mcpServerOpenaiFormElicitation": false,
                    "requestAttestation": false
                }
            }
        })
    );
    let initialized = RpcNotification::new("initialized", json!({})).unwrap();
    assert_eq!(
        serde_json::to_value(initialized).unwrap(),
        json!({"method": "initialized", "params": {}})
    );

    let start = ThreadStartParams {
        model: Some("gpt-test".to_owned()),
        approval_policy: ApprovalPolicy::OnRequest,
        cwd: "/workspace".to_owned(),
        sandbox: SandboxMode::WorkspaceWrite,
        service_name: "gatehouse".to_owned(),
        config: None,
    };
    start.ensure_valid().unwrap();
    assert_eq!(
        serde_json::to_value(start).unwrap(),
        json!({
            "model": "gpt-test",
            "approvalPolicy": "on-request",
            "cwd": "/workspace",
            "sandbox": "workspace-write",
            "serviceName": "gatehouse"
        })
    );

    let resume = ThreadResumeParams {
        thread_id: "thread-1".to_owned(),
        model: None,
        approval_policy: ApprovalPolicy::Never,
        cwd: "/workspace".to_owned(),
        sandbox: SandboxMode::ReadOnly,
        config: None,
    };
    resume.ensure_valid().unwrap();
    assert_eq!(
        serde_json::to_value(resume).unwrap(),
        json!({
            "threadId": "thread-1",
            "approvalPolicy": "never",
            "cwd": "/workspace",
            "sandbox": "read-only"
        })
    );
}

#[test]
fn turn_and_probe_requests_are_bounded() {
    let turn = TurnStartParams::text("thread-1", "message-1", "Run tests").unwrap();
    assert_eq!(
        serde_json::to_value(turn).unwrap(),
        json!({
            "threadId": "thread-1",
            "input": [{"type": "text", "text": "Run tests"}],
            "clientUserMessageId": "message-1"
        })
    );
    assert_eq!(
        serde_json::to_value(TurnInterruptParams::new("thread-1", "turn-1").unwrap()).unwrap(),
        json!({"threadId": "thread-1", "turnId": "turn-1"})
    );
    assert_eq!(
        serde_json::to_value(ModelListParams::default()).unwrap(),
        json!({"limit": 1000, "includeHidden": false})
    );
    assert!(TurnStartParams::text("thread", "message", "x".repeat(1_048_577)).is_err());
}

#[test]
fn incoming_messages_require_one_unambiguous_rpc_shape() {
    let response = IncomingMessage::parse(br#"{"id":1,"result":{"ok":true}}"#).unwrap();
    assert!(matches!(
        response,
        IncomingMessage::Response {
            id: RpcId::Integer(1),
            ..
        }
    ));
    let error =
        IncomingMessage::parse(br#"{"id":"a","error":{"code":-32001,"message":"busy"}}"#).unwrap();
    assert!(matches!(error, IncomingMessage::Error { .. }));
    assert!(matches!(
        IncomingMessage::parse(br#"{"id":1,"result":{},"error":{"code":1,"message":"bad"}}"#),
        Err(WireError::InvalidMessage)
    ));
    assert!(IncomingMessage::parse(br"[]").is_err());
}

#[test]
fn notifications_validate_and_preserve_unknown_methods() {
    let text = "x".repeat(8_192);
    let notification = CodexNotification::parse(
        "item/agentMessage/delta".to_owned(),
        json!({
            "threadId": "thread-1",
            "turnId": "turn-1",
            "itemId": "item-1",
            "delta": text
        }),
    )
    .unwrap();
    assert!(matches!(notification, CodexNotification::TextDelta { .. }));

    let unknown =
        CodexNotification::parse("future/event".to_owned(), json!({"new": true})).unwrap();
    assert!(matches!(
        unknown,
        CodexNotification::Unknown { method, .. } if method == "future/event"
    ));
}

#[test]
fn command_file_and_permission_approvals_are_fail_closed() {
    let command = IncomingMessage::parse(
        br#"{"id":"approval-1","method":"item/commandExecution/requestApproval","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-1","startedAtMs":1,"command":"cargo test"}}"#,
    )
    .unwrap();
    let IncomingMessage::Request(command) = command else {
        panic!("expected request");
    };
    assert!(matches!(command.kind, InteractionKind::CommandApproval));
    assert_eq!(
        approval_result(&command.kind, ApprovalDecision::AllowSession).unwrap(),
        json!({"decision": "acceptForSession"})
    );
    assert_eq!(
        approval_result(&command.kind, ApprovalDecision::Deny).unwrap(),
        json!({"decision": "decline"})
    );

    let permission = IncomingMessage::parse(
        br#"{"id":2,"method":"item/permissions/requestApproval","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-2","startedAtMs":1,"cwd":"/workspace","permissions":{"network":{"enabled":true}}}}"#,
    )
    .unwrap();
    let IncomingMessage::Request(permission) = permission else {
        panic!("expected request");
    };
    assert_eq!(
        approval_result(&permission.kind, ApprovalDecision::Deny).unwrap(),
        json!({"permissions": {}, "scope": "turn"})
    );
}

#[test]
fn user_input_and_mcp_elicitation_answers_are_structural() {
    let request = IncomingMessage::parse(
        br#"{"id":3,"method":"item/tool/requestUserInput","params":{"threadId":"thread-1","turnId":"turn-1","itemId":"item-1","questions":[{"id":"choice","header":"Choice","question":"Pick one"}]}}"#,
    )
    .unwrap();
    let IncomingMessage::Request(request) = request else {
        panic!("expected request");
    };
    let InteractionKind::ToolUserInput { question_ids } = request.kind else {
        panic!("expected user input");
    };
    assert_eq!(
        user_input_result(&question_ids, "first").unwrap(),
        json!({"answers": {"choice": {"answers": ["first"]}}})
    );
    assert_eq!(
        mcp_input_result(r#"{"name":"Ada"}"#).unwrap(),
        json!({"action": "accept", "content": {"name": "Ada"}})
    );
    assert!(mcp_input_result("not-json").is_err());
}

#[test]
fn typed_responses_reject_missing_or_unbounded_required_data() {
    let thread = ThreadResponse::parse(json!({"thread": {"id": "thread-1"}})).unwrap();
    assert_eq!(thread.thread.id, "thread-1");
    assert!(ThreadResponse::parse(json!({"thread": {}})).is_err());

    let models = ModelListResponse::parse(json!({
        "data": [{"model": "gpt-test"}],
        "nextCursor": null
    }))
    .unwrap();
    assert_eq!(models.models(), vec!["gpt-test"]);
}

#[test]
fn unsupported_server_request_can_be_rejected_with_rpc_error() {
    let message =
        IncomingMessage::parse(br#"{"id":9,"method":"future/privileged","params":{}}"#).unwrap();
    let IncomingMessage::Request(request) = message else {
        panic!("expected request");
    };
    assert!(matches!(request.kind, InteractionKind::Unsupported));
    assert_eq!(
        error_response(&request.id, -32601, "Method not supported").unwrap(),
        json!({"id": 9, "error": {"code": -32601, "message": "Method not supported"}})
    );
}

#[test]
fn malformed_request_params_do_not_become_approvals() {
    assert!(
        IncomingMessage::parse(
            br#"{"id":1,"method":"item/fileChange/requestApproval","params":{"threadId":"thread-1"}}"#
        )
        .is_err()
    );
    let too_many = Value::Array(
        (0..4)
            .map(|index| {
                json!({"id": format!("q{index}"), "header": "Question", "question": "Answer?"})
            })
            .collect(),
    );
    let raw = serde_json::to_vec(&json!({
        "id": 1,
        "method": "item/tool/requestUserInput",
        "params": {
            "threadId": "thread-1",
            "turnId": "turn-1",
            "itemId": "item-1",
            "questions": too_many
        }
    }))
    .unwrap();
    assert!(IncomingMessage::parse(&raw).is_err());
}

#[test]
fn usage_preserves_optional_cache_and_reasoning_counters() {
    let notification = crate::CodexNotification::parse(
        "thread/tokenUsage/updated".into(),
        serde_json::json!({
            "threadId": "thread-1", "turnId": "turn-1",
            "tokenUsage": {"total": {"inputTokens": 12, "outputTokens": 8,
                "cachedInputTokens": 0, "reasoningOutputTokens": 3}}
        }),
    )
    .unwrap();
    let crate::CodexNotification::Usage(usage) = notification else {
        panic!("usage expected");
    };
    assert_eq!(usage.cache_read, Some(0));
    assert_eq!(usage.reasoning, Some(3));
}

#[test]
fn text_delta_accepts_whitespace_without_accepting_invalid_types() {
    for delta in [json!(""), json!("\n "), json!(4), json!("\0")] {
        let result = crate::CodexNotification::parse(
            "item/agentMessage/delta".into(),
            json!({
                "threadId": "thread_one", "turnId": "turn_one", "delta": delta
            }),
        );
        assert_eq!(
            result.is_ok(),
            delta.as_str().is_some_and(|s| !s.contains('\0'))
        );
    }
}
