use serde_json::{Value, json};

use crate::{
    ClaudeContentBlock, ClaudeControlRequest, ClaudeInput, ClaudeOutput, ClaudeStreamDelta,
    ClaudeWireError,
};

const SESSION_ID: &str = "550e8400-e29b-41d4-a716-446655440000";
const TURN_ID: &str = "018f47a2-7b4e-7d9a-8f31-6a4aa4931474";

#[test]
fn user_messages_use_the_bounded_sdk_shape() {
    let input = ClaudeInput::user_message(TURN_ID, "inspect this").unwrap();
    assert_eq!(input.as_value()["type"], "user");
    assert_eq!(input.as_value()["message"]["role"], "user");
    assert_eq!(
        input.as_value()["message"]["content"][0]["text"],
        "inspect this"
    );
    assert_eq!(input.as_value()["uuid"], TURN_ID);
    assert!(input.encode(32).is_err());
    assert!(input.encode(4_096).unwrap().ends_with(b"\n"));
}

#[test]
fn input_rejects_invalid_ids_and_oversized_text() {
    assert!(ClaudeInput::user_message("not-a-uuid", "hello").is_err());
    let text = "x".repeat(1_048_577);
    assert!(ClaudeInput::user_message(TURN_ID, &text).is_err());
}

#[test]
fn init_is_structurally_validated() {
    let output = decode(&json!({
        "type": "system",
        "subtype": "init",
        "session_id": SESSION_ID,
        "claude_code_version": "2.1.227",
        "model": "claude-sonnet-5",
        "capabilities": ["interrupt_receipt_v1", "future_capability"],
    }));
    let ClaudeOutput::Init(init) = output else {
        panic!("expected init");
    };
    assert_eq!(init.session_id(), SESSION_ID);
    assert_eq!(init.capabilities().len(), 2);

    let invalid = json!({
        "type": "system",
        "subtype": "init",
        "session_id": "../../transcript",
        "claude_code_version": "2.1.227",
    });
    assert!(decode_result(&invalid).is_err());
}

#[test]
fn assistant_content_preserves_unknown_blocks() {
    let output = decode(&json!({
        "type": "assistant",
        "session_id": SESSION_ID,
        "message": {
            "content": [
                {"type": "text", "text": "hello"},
                {"type": "tool_use", "id": "tool-1", "name": "Read", "input": {"file_path": "README.md"}},
                {"type": "future_block", "value": 42}
            ]
        }
    }));
    let ClaudeOutput::Assistant(message) = output else {
        panic!("expected assistant message");
    };
    assert!(matches!(message.content()[0], ClaudeContentBlock::Text(_)));
    assert!(matches!(
        message.content()[1],
        ClaudeContentBlock::ToolUse { .. }
    ));
    assert!(matches!(
        message.content()[2],
        ClaudeContentBlock::Unknown(_)
    ));
}

#[test]
fn stream_deltas_and_results_are_typed() {
    let output = decode(&json!({
        "type": "stream_event",
        "session_id": SESSION_ID,
        "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "hi"}}
    }));
    let ClaudeOutput::StreamEvent(event) = output else {
        panic!("expected stream event");
    };
    assert_eq!(event.delta(), &ClaudeStreamDelta::Text("hi".to_owned()));

    let output = decode(&json!({
        "type": "result",
        "subtype": "success",
        "session_id": SESSION_ID,
        "is_error": false,
        "result": "done",
        "user_message_uuid": TURN_ID,
        "usage": {"input_tokens": 12, "output_tokens": 7},
        "errors": []
    }));
    let ClaudeOutput::Result(result) = output else {
        panic!("expected result");
    };
    assert_eq!(result.usage().input_tokens, 12);
    assert_eq!(result.user_message_uuid(), Some(TURN_ID));

    let output = decode(&json!({
        "type": "result",
        "subtype": "error_during_execution",
        "session_id": SESSION_ID,
        "is_error": true,
        "result": null,
        "errors": ["failed"]
    }));
    let ClaudeOutput::Result(result) = output else {
        panic!("expected error result");
    };
    assert_eq!(result.result(), None);
}

#[test]
fn permission_requests_keep_provider_ids_private_to_the_wire() {
    let output = decode(&json!({
        "type": "control_request",
        "request_id": "provider-request-1",
        "request": {
            "subtype": "can_use_tool",
            "tool_name": "Bash",
            "tool_use_id": "tool-1",
            "input": {"command": "cargo test"},
            "title": "Run tests",
            "requires_user_interaction": false
        }
    }));
    let ClaudeOutput::ControlRequest(ClaudeControlRequest::Permission(request)) = output else {
        panic!("expected permission request");
    };
    assert_eq!(request.request_id(), "provider-request-1");
    assert_eq!(request.tool_name(), "Bash");
    assert_eq!(request.title(), Some("Run tests"));
}

#[test]
fn unknown_messages_are_preserved_and_lines_are_capped() {
    let value = json!({"type": "future_event", "subtype": "v2", "payload": {"a": 1}});
    let output = decode(&value);
    let ClaudeOutput::Unknown(event) = output else {
        panic!("expected unknown event");
    };
    assert_eq!(event.provider_type(), "future_event/v2");
    assert_eq!(event.raw(), &value);

    let bytes = serde_json::to_vec(&value).unwrap();
    assert!(matches!(
        ClaudeOutput::decode(&bytes, bytes.len() - 1),
        Err(ClaudeWireError::TooLarge { .. })
    ));
}

fn decode(value: &Value) -> ClaudeOutput {
    decode_result(value).unwrap()
}

fn decode_result(value: &Value) -> Result<ClaudeOutput, ClaudeWireError> {
    let bytes = serde_json::to_vec(value).unwrap();
    ClaudeOutput::decode(&bytes, 1_048_576)
}
