//! The one-turn Claude stream behind the native orchestrator CLI tests. It records what the
//! orchestrator handed it in `fixture-capture.json` so the test can check the harness boundary.

use super::common::{Result, emit, print_line};
use serde_json::{Value, json};
use std::io::BufRead;
use std::process::ExitCode;

const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";

pub fn run(arguments: &[String]) -> Result {
    emit(
        &json!({"type": "system", "subtype": "init", "session_id": SESSION, "claude_code_version": "2.1.227", "model": "fixture-small", "capabilities": []}),
    )?;
    let mut message = None;
    for line in std::io::stdin().lock().lines() {
        let request: Value = serde_json::from_str(&line?)?;
        if request["type"] == "control_request" {
            let response = if request["request"]["subtype"] == "initialize" {
                json!({"models": [{"value": "fixture-small"}, {"value": "fixture-large"}]})
            } else {
                json!({})
            };
            emit(
                &json!({"type": "control_response", "response": {"subtype": "success", "request_id": request["request_id"], "response": response}}),
            )?;
        } else if request["type"] == "user" {
            message = Some(request);
            break;
        }
    }
    let message = message.ok_or("expected user message")?;
    let home = std::path::PathBuf::from(std::env::var_os("HOME").ok_or("HOME is not set")?);
    let environment = |name: &str| std::env::var_os(name);
    let capture = json!({
        "home": home,
        "message": message,
        "arguments": arguments,
        "unrelated_seen": environment("ORCH_UNRELATED_SECRET").is_some() || environment("OPENAI_API_KEY").is_some(),
        "credential_received": environment("ANTHROPIC_API_KEY").is_some_and(|value| value == "mock-provider-value"),
        "asset": std::fs::read_to_string(home.join("instructions.txt"))?,
    });
    std::fs::write("fixture-capture.json", capture.to_string())?;
    let uuid = &message["uuid"];
    match message["message"]["content"][0]["text"].as_str() {
        Some("invalid-protocol") => {
            print_line("{invalid-json")?;
            return Ok(ExitCode::from(2));
        }
        Some("failed-turn") => {
            emit(
                &json!({"type": "result", "subtype": "error_during_execution", "session_id": SESSION, "user_message_uuid": uuid, "is_error": true, "errors": ["fixture turn failed"]}),
            )?;
            return Ok(ExitCode::SUCCESS);
        }
        _ => {}
    }
    emit(
        &json!({"type": "stream_event", "session_id": SESSION, "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "fixture reply"}}}),
    )?;
    emit(
        &json!({"type": "stream_event", "session_id": SESSION, "event": {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}}}),
    )?;
    emit(
        &json!({"type": "result", "subtype": "success", "session_id": SESSION, "user_message_uuid": uuid, "is_error": false, "result": "complete", "errors": [], "usage": {"input_tokens": 7, "output_tokens": 3}}),
    )?;
    Ok(ExitCode::SUCCESS)
}
