//! The native Claude stream the browser journeys drive.

use super::common::{Result, current_message, describe, emit, is_stop_request, text_parts};
use serde_json::{Value, json};
use std::io::BufRead;
use std::os::unix::fs::PermissionsExt;
use std::process::ExitCode;

const SESSION: &str = "550e8400-e29b-41d4-a716-446655440000";

fn send(mut value: Value) -> Result<()> {
    value["session_id"] = json!(SESSION);
    emit(&value)
}

fn models() -> Value {
    let models: Vec<Value> = ["fixture-small", "fixture-next", "fixture-large"]
        .into_iter()
        .map(|name| {
            let tunable = name != "fixture-large";
            json!({"value": name, "supportsEffort": tunable,
                "supportedEffortLevels": if tunable { json!(["low", "high"]) } else { json!([]) },
                "supportsAutoMode": tunable})
        })
        .collect();
    json!({ "models": models })
}

pub fn run() -> Result {
    send(
        json!({"type": "system", "subtype": "init", "model": "fixture-small", "claude_code_version": "2.1.227", "capabilities": []}),
    )?;
    let mut turn = 0;
    let mut held: Option<Value> = None;
    for line in std::io::stdin().lock().lines() {
        let message: Value = serde_json::from_str(&line?)?;
        if message["type"] == "control_request" {
            let subtype = &message["request"]["subtype"];
            let result = if subtype == "initialize" {
                models()
            } else {
                json!({})
            };
            send(
                json!({"type": "control_response", "response": {"subtype": "success", "request_id": message["request_id"], "response": result}}),
            )?;
            if subtype == "interrupt"
                && let Some(uuid) = held.take()
            {
                send(
                    json!({"type": "result", "subtype": "error_during_execution", "user_message_uuid": uuid, "is_error": true, "result": "Response stopped.", "errors": [], "usage": {"input_tokens": 0, "output_tokens": 0}}),
                )?;
            }
            continue;
        }
        if message["type"] != "user" {
            continue;
        }
        turn += 1;
        let text = text_parts(&message["message"]["content"]);
        if is_stop_request(&text) {
            held = Some(message["uuid"].clone());
            send(
                json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": "Waiting for cancellation."}}}),
            )?;
            continue;
        }
        let reply = reply(turn, &text)?;
        let thinking = format!("Planning fixture turn {turn}.");
        send(
            json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "thinking_delta", "thinking": thinking}}}),
        )?;
        send(
            json!({"type": "assistant", "message": {"content": [{"type": "thinking", "thinking": thinking, "signature": "fixture"}]}}),
        )?;
        send(
            json!({"type": "stream_event", "event": {"type": "content_block_delta", "delta": {"type": "text_delta", "text": reply}}}),
        )?;
        let (window, utilization) = if turn == 1 {
            ("five_hour", 0.42)
        } else {
            ("seven_day", 0.17)
        };
        send(
            json!({"type": "rate_limit_event", "rate_limit_info": {"status": "allowed", "rateLimitType": window, "utilization": utilization, "resetsAt": 1_800_000_000}}),
        )?;
        send(
            json!({"type": "stream_event", "event": {"type": "message_delta", "delta": {"stop_reason": "end_turn", "stop_sequence": null}}}),
        )?;
        send(
            json!({"type": "result", "subtype": "success", "user_message_uuid": message["uuid"], "is_error": false, "result": format!("Completed fixture turn {turn}."), "errors": [], "usage": {"input_tokens": 7, "output_tokens": 3, "cache_read_input_tokens": 11, "cache_creation_input_tokens": 2}}),
        )?;
    }
    Ok(ExitCode::SUCCESS)
}

fn reply(turn: u32, text: &str) -> Result<String> {
    let prompt = current_message(text);
    if prompt.contains("Verify native auth snapshot") {
        return verify_native_auth();
    }
    Ok(if prompt.contains("switch-test:") {
        describe("Claude", turn, text)
    } else if turn == 1 {
        "Browser fixture reply. The runtime is connected.".to_owned()
    } else {
        format!("Browser fixture follow-up {turn}. The second turn completed.")
    })
}

// The imported login arrives as a private file and never as an API key environment.
fn verify_native_auth() -> Result<String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    let path = std::path::Path::new(&home).join(".claude/.credentials.json");
    let auth: Value = serde_json::from_slice(&std::fs::read(&path)?)?;
    if auth["claudeAiOauth"]["accessToken"] != "mock-native-browser-only" {
        return Err("native auth snapshot holds an unexpected token".into());
    }
    if std::fs::metadata(&path)?.permissions().mode() & 0o7777 != 0o600 {
        return Err("native auth snapshot is not private".into());
    }
    if ["ANTHROPIC_API_KEY", "HARNESS_AUTH_FILE"]
        .iter()
        .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
    {
        return Err("native auth arrived with an API key environment".into());
    }
    Ok("Native snapshot verified: private file, no API key environment.".to_owned())
}
