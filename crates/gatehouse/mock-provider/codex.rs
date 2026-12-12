//! The Codex 0.146.1 app-server JSON-RPC stream on stdin and stdout.

use super::common::{Result, describe, emit, halves, is_stop_request, process, text_parts};
use serde_json::{Value, json};
use std::io::BufRead;
use std::process::ExitCode;

const LINE_LIMIT: usize = 2 * 1024 * 1024;

struct Session {
    thread: String,
    turn: u32,
    held: Option<String>,
}

impl Session {
    fn notify(&self, method: &str, mut params: Value) -> Result<()> {
        params["threadId"] = json!(self.thread);
        emit(&json!({"method": method, "params": params}))
    }

    fn complete(&self, turn: &str, status: &str) -> Result<()> {
        self.notify(
            "turn/completed",
            json!({"turn": {"id": turn, "status": status, "items": [], "error": null}}),
        )
    }

    fn ensure_thread(&self, params: &Value) -> Result<()> {
        if params["threadId"] == self.thread.as_str() {
            Ok(())
        } else {
            Err("fixture thread identity mismatch".into())
        }
    }

    // Answers one request; None means the method already wrote its own response.
    fn answer(&mut self, id: &Value, method: &str, params: &Value) -> Result<Option<Value>> {
        Ok(Some(match method {
            "initialize" => {
                json!({"codexHome": "/fixture/.codex", "platformFamily": "unix", "platformOs": "linux", "userAgent": "gatehouse/0.146.1 (codex-browser-fixture)"})
            }
            "model/list" => {
                let models: Vec<Value> = ["fixture-codex", "fixture-codex-next"]
                    .into_iter()
                    .map(|name| json!({"model": name, "defaultReasoningEffort": "low", "supportedReasoningEfforts": [{"reasoningEffort": "low"}, {"reasoningEffort": "high"}]}))
                    .collect();
                json!({"data": models, "nextCursor": null})
            }
            "thread/start" | "thread/resume" => json!({"thread": {"id": self.thread}}),
            "turn/start" => {
                self.ensure_thread(params)?;
                self.start_turn(id, params)?;
                return Ok(None);
            }
            "turn/interrupt" => {
                self.ensure_thread(params)?;
                emit(&json!({"id": id, "result": {}}))?;
                if let Some(turn) = self.held.take() {
                    self.complete(&turn, "interrupted")?;
                }
                return Ok(None);
            }
            _ => {
                emit(
                    &json!({"id": id, "error": {"code": -32601, "message": "Unsupported fixture method"}}),
                )?;
                return Ok(None);
            }
        }))
    }

    fn start_turn(&mut self, id: &Value, params: &Value) -> Result<()> {
        self.turn += 1;
        let turn = format!("fixture-turn-{}", self.turn);
        let text = text_parts(&params["input"]);
        emit(&json!({"id": id, "result": {"turn": {"id": turn}}}))?;
        self.notify(
            "turn/started",
            json!({"turn": {"id": turn, "status": "inProgress", "items": []}}),
        )?;
        let reply = if is_stop_request(&text) {
            self.held = Some(turn.clone());
            "Waiting for cancellation.".to_owned()
        } else {
            describe("Codex", self.turn, &text)
        };
        for delta in halves(&reply) {
            self.notify(
                "item/agentMessage/delta",
                json!({"turnId": turn, "itemId": format!("agent-{}", self.turn), "delta": delta}),
            )?;
        }
        if self.held.is_none() {
            let usage =
                json!({"total": {"inputTokens": self.turn * 12, "outputTokens": self.turn * 5}});
            self.notify(
                "thread/tokenUsage/updated",
                json!({"turnId": turn, "tokenUsage": usage}),
            )?;
            self.complete(&turn, "completed")?;
        }
        Ok(())
    }
}

pub fn run() -> Result {
    let mut session = Session {
        thread: format!("thread-{}", process()),
        turn: 0,
        held: None,
    };
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.len() > LINE_LIMIT {
            return Err("fixture request exceeds limit".into());
        }
        let message: Value = serde_json::from_str(&line)?;
        let Some(id) = message.get("id") else {
            continue;
        };
        let method = message["method"].as_str().unwrap_or_default();
        if let Some(result) = session.answer(id, method, &message["params"])? {
            emit(&json!({"id": id, "result": result}))?;
        }
    }
    Ok(ExitCode::SUCCESS)
}
