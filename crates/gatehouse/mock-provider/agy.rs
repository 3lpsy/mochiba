use crate::common::{Result, emit, text_parts};
use serde_json::{Value, json};
use std::{io::BufRead, process::ExitCode};

pub fn run(args: &[String]) -> Result {
    if args != ["acp", "--sandbox", "--disable-telemetry"] {
        return Err("expected sandboxed ACP over stdio".into());
    }
    let mut authenticated = false;
    let mut lines = std::io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let request: Value = serde_json::from_str(&line?)?;
        let id = &request["id"];
        let params = &request["params"];
        let result = match request["method"].as_str() {
            Some("initialize") if params["protocolVersion"] == 1 => json!({
                "protocolVersion":1,
                "agentInfo":{"name":"Fixture ACP server","version":"1.0.0"},
                "agentCapabilities":{"sessionCapabilities":{"resume":{}}},
                "authMethods":[{"id":"gemini-api-key"}]
            }),
            Some("session/new") if !authenticated => {
                emit(
                    &json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Authentication required"}}),
                )?;
                continue;
            }
            Some("authenticate") if params["methodId"] == "gemini-api-key" => {
                if std::env::var("GEMINI_API_KEY").as_deref() != Ok("fixture-gemini-key")
                    || std::env::var_os("OPENAI_API_KEY").is_some()
                {
                    return Err("unexpected credential scope".into());
                }
                authenticated = true;
                json!({})
            }
            Some("session/new") if params["cwd"].as_str() == std::env::current_dir()?.to_str() => {
                json!({"sessionId":"fixture-session",
                    "modes":{"currentModeId":"default","availableModes":[{"id":"default"},{"id":"plan"}]},
                    "configOptions":[{"id":"model","category":"model","type":"select","currentValue":"gemini-fixture","options":[{"value":"gemini-fixture"}]}]})
            }
            Some("session/set_mode")
                if params["sessionId"] == "fixture-session"
                    && matches!(params["modeId"].as_str(), Some("default" | "plan")) =>
            {
                json!({})
            }
            Some("session/prompt") if params["sessionId"] == "fixture-session" => {
                emit(
                    &json!({"jsonrpc":"2.0","id":"permission","method":"session/request_permission","params":{
                        "sessionId":"fixture-session","toolCall":{"title":"Edit fixture"},
                        "options":[{"optionId":"allow","kind":"allow_once"},{"optionId":"deny","kind":"reject_once"}]
                    }}),
                )?;
                let reply: Value =
                    serde_json::from_str(&lines.next().ok_or("missing permission reply")??)?;
                if reply["id"] != "permission" || reply["result"]["outcome"]["optionId"] != "deny" {
                    return Err("expected a single-use denial".into());
                }
                let text = text_parts(&params["prompt"]);
                emit(&json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":"fixture-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}
                }}))?;
                json!({"stopReason":"end_turn"})
            }
            _ => return Err("unexpected ACP request".into()),
        };
        emit(&json!({"jsonrpc":"2.0","id":id,"result":result}))?;
    }
    Ok(ExitCode::SUCCESS)
}
