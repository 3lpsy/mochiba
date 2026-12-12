use serde_json::{Value, json};

use crate::{
    EventData, HealthResponse, MAX_SSE_EVENT_BYTES, ModelRef, OpenApiDocument, OpenCodeEvent,
    OpenCodeWireError, PermissionResponse, PromptRequest, ProviderPart, ProviderToolStatus,
};

#[test]
fn health_requires_a_healthy_bounded_semantic_payload() {
    let health = HealthResponse::decode(br#"{"healthy":true,"version":"1.17.7"}"#).unwrap();
    assert_eq!(health.version, "1.17.7");
    assert!(HealthResponse::decode(br#"{"healthy":false,"version":"1.17.7"}"#).is_err());
}

#[test]
fn model_and_prompt_validate_before_serialization() {
    let model = ModelRef::parse("openai/gpt-5").unwrap();
    let prompt = PromptRequest::text("hello", Some(model)).unwrap();
    assert_eq!(prompt.parts.len(), 1);
    assert!(ModelRef::parse("missing-provider-separator").is_err());
    assert!(PromptRequest::text("", None).is_err());
}

#[test]
fn live_schema_must_contain_every_operation_the_adapter_uses() {
    let mut paths = serde_json::Map::new();
    for (path, method) in [
        ("/global/health", "get"),
        ("/event", "get"),
        ("/session", "post"),
        ("/session/{sessionID}", "get"),
        ("/session/status", "get"),
        ("/session/{sessionID}/prompt_async", "post"),
        ("/session/{sessionID}/abort", "post"),
        ("/permission/{requestID}/reply", "post"),
        ("/question/{requestID}/reply", "post"),
    ] {
        paths.insert(path.to_owned(), json!({ (method): {} }));
    }
    let document = serde_json::to_vec(&json!({ "openapi": "3.1.0", "paths": paths })).unwrap();
    assert!(OpenApiDocument::decode(&document).is_ok());

    let incomplete = br#"{"openapi":"3.1.0","paths":{}}"#;
    assert!(OpenApiDocument::decode(incomplete).is_err());
}

#[test]
fn unknown_events_are_preserved_without_loss() {
    let raw = json!({
        "id": "evt_future",
        "type": "future.provider.event",
        "properties": { "nested": [1, 2, 3] }
    });
    let event = OpenCodeEvent::decode(&serde_json::to_vec(&raw).unwrap()).unwrap();
    assert!(matches!(event.data(), EventData::Other));
    assert_eq!(event.raw(), &raw);
    assert_eq!(event.event_type(), "future.provider.event");
}

#[test]
fn text_deltas_are_structurally_validated() {
    let event = decode_event(&json!({
        "type": "message.part.delta",
        "properties": {
            "sessionID": "ses_one",
            "messageID": "msg_one",
            "partID": "prt_one",
            "field": "text",
            "delta": "hello"
        }
    }));
    let EventData::PartDelta(delta) = event.data() else {
        panic!("expected part delta");
    };
    assert_eq!(delta.delta, "hello");

    let invalid = json!({
        "type": "message.part.delta",
        "properties": { "sessionID": "other", "messageID": "msg_one" }
    });
    assert!(OpenCodeEvent::decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
}

#[test]
fn tool_updates_decode_to_a_bounded_normal_form() {
    let event = decode_event(&json!({
        "type": "message.part.updated",
        "properties": {
            "sessionID": "ses_one",
            "part": {
                "id": "prt_tool",
                "sessionID": "ses_one",
                "messageID": "msg_one",
                "type": "tool",
                "callID": "call_one",
                "tool": "bash",
                "state": {
                    "status": "completed",
                    "title": "Run command",
                    "output": ""
                }
            }
        }
    }));
    let EventData::PartUpdated(update) = event.data() else {
        panic!("expected part update");
    };
    assert!(matches!(
        &update.part,
        ProviderPart::Tool {
            status: ProviderToolStatus::Completed { output, .. },
            ..
        } if output.is_empty()
    ));
}

#[test]
fn permission_v2_is_normalized_but_keeps_details() {
    let event = decode_event(&json!({
        "type": "permission.v2.asked",
        "properties": {
            "id": "per_one",
            "sessionID": "ses_one",
            "action": "bash",
            "resources": ["cargo test"],
            "metadata": { "safe": true }
        }
    }));
    let EventData::Permission(permission) = event.data() else {
        panic!("expected permission");
    };
    assert_eq!(permission.summary, "bash: cargo test");
    assert_eq!(
        serde_json::to_value(PermissionResponse::Always).unwrap(),
        Value::String("always".to_owned())
    );
}

#[test]
fn event_size_is_rejected_before_json_allocation() {
    let bytes = vec![b' '; MAX_SSE_EVENT_BYTES + 1];
    assert!(matches!(
        OpenCodeEvent::decode(&bytes),
        Err(OpenCodeWireError::TooLarge { .. })
    ));
}

fn decode_event(value: &Value) -> OpenCodeEvent {
    OpenCodeEvent::decode(&serde_json::to_vec(&value).unwrap()).unwrap()
}

#[test]
fn text_deltas_preserve_whitespace_and_empty_chunks() {
    for text in ["", " ", "\n\t"] {
        let event = decode_event(&json!({
            "type": "message.part.delta",
            "properties": {"sessionID": "ses_one", "messageID": "msg_one",
                "partID": "prt_one", "field": "text", "delta": text}
        }));
        let EventData::PartDelta(delta) = event.data() else {
            panic!("expected delta")
        };
        assert_eq!(delta.delta, text);
    }
}
