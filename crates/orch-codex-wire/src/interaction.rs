use std::collections::BTreeSet;

use serde_json::Value;

use crate::validation::{
    MAX_ID_BYTES, MAX_SHORT_TEXT_BYTES, MAX_TEXT_BYTES, ensure_json, ensure_text, optional_str,
    required_id, required_str,
};
use crate::{RpcId, WireError};

#[derive(Debug, Clone, PartialEq)]
pub struct ServerInteraction {
    pub id: RpcId,
    pub method: String,
    pub thread_id: Option<String>,
    pub provider_turn_id: Option<String>,
    pub params: Value,
    pub kind: InteractionKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InteractionKind {
    CommandApproval,
    FileApproval,
    PermissionApproval { requested: Value },
    ToolUserInput { question_ids: Vec<String> },
    McpElicitation,
    Unsupported,
}

impl ServerInteraction {
    pub fn parse(id: RpcId, method: String, params: Value) -> Result<Self, WireError> {
        id.ensure_valid()?;
        ensure_text(&method, "method", 256)?;
        ensure_json(&params, "params")?;
        let (thread_id, provider_turn_id, kind) = match method.as_str() {
            "item/commandExecution/requestApproval" => approval(&params, false)?,
            "item/fileChange/requestApproval" => approval(&params, true)?,
            "item/permissions/requestApproval" => permission(&params)?,
            "item/tool/requestUserInput" => tool_input(&params)?,
            "mcpServer/elicitation/request" => mcp_elicitation(&params)?,
            _ => (None, None, InteractionKind::Unsupported),
        };
        Ok(Self {
            id,
            method,
            thread_id,
            provider_turn_id,
            params,
            kind,
        })
    }

    pub fn summary(&self) -> String {
        match &self.kind {
            InteractionKind::CommandApproval => {
                optional_str(&self.params, "reason", MAX_SHORT_TEXT_BYTES)
                    .ok()
                    .flatten()
                    .or_else(|| {
                        self.params
                            .get("command")
                            .and_then(Value::as_str)
                            .filter(|command| command.len() <= MAX_SHORT_TEXT_BYTES)
                    })
                    .unwrap_or("Codex requests permission to run a command")
                    .to_owned()
            }
            InteractionKind::FileApproval => self
                .params
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("Codex requests permission to change files")
                .to_owned(),
            InteractionKind::PermissionApproval { .. } => self
                .params
                .get("reason")
                .and_then(Value::as_str)
                .unwrap_or("Codex requests additional permissions")
                .to_owned(),
            InteractionKind::ToolUserInput { .. } => tool_prompt(&self.params),
            InteractionKind::McpElicitation => self
                .params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("An MCP server requests input")
                .to_owned(),
            InteractionKind::Unsupported => format!("Unsupported Codex request: {}", self.method),
        }
    }
}

fn approval(
    params: &Value,
    is_file: bool,
) -> Result<(Option<String>, Option<String>, InteractionKind), WireError> {
    let thread_id = required_id(params, "threadId")?.to_owned();
    let turn_id = required_id(params, "turnId")?.to_owned();
    required_id(params, "itemId")?;
    required_integer(params, "startedAtMs")?;
    optional_str(params, "reason", MAX_SHORT_TEXT_BYTES)?;
    if !is_file {
        optional_str(params, "command", MAX_TEXT_BYTES)?;
        optional_str(params, "cwd", 4_096)?;
    }
    Ok((
        Some(thread_id),
        Some(turn_id),
        if is_file {
            InteractionKind::FileApproval
        } else {
            InteractionKind::CommandApproval
        },
    ))
}

fn permission(
    params: &Value,
) -> Result<(Option<String>, Option<String>, InteractionKind), WireError> {
    let thread_id = required_id(params, "threadId")?.to_owned();
    let turn_id = required_id(params, "turnId")?.to_owned();
    required_id(params, "itemId")?;
    required_integer(params, "startedAtMs")?;
    ensure_text(required_str(params, "cwd")?, "cwd", 4_096)?;
    let requested = params
        .get("permissions")
        .cloned()
        .filter(Value::is_object)
        .ok_or_else(|| WireError::invalid("permissions", "must be an object"))?;
    ensure_json(&requested, "permissions")?;
    Ok((
        Some(thread_id),
        Some(turn_id),
        InteractionKind::PermissionApproval { requested },
    ))
}

fn tool_input(
    params: &Value,
) -> Result<(Option<String>, Option<String>, InteractionKind), WireError> {
    let thread_id = required_id(params, "threadId")?.to_owned();
    let turn_id = required_id(params, "turnId")?.to_owned();
    required_id(params, "itemId")?;
    let questions = params
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| WireError::invalid("questions", "must be an array"))?;
    if !(1..=3).contains(&questions.len()) {
        return Err(WireError::invalid(
            "questions",
            "must contain one to three questions",
        ));
    }
    let mut seen = BTreeSet::new();
    let mut question_ids = Vec::with_capacity(questions.len());
    for question in questions {
        let id = required_id(question, "id")?.to_owned();
        ensure_text(
            required_str(question, "question")?,
            "question",
            MAX_SHORT_TEXT_BYTES,
        )?;
        ensure_text(required_str(question, "header")?, "header", 256)?;
        if let Some(options) = question.get("options").filter(|value| !value.is_null()) {
            let options = options
                .as_array()
                .ok_or_else(|| WireError::invalid("questions.options", "must be an array"))?;
            if options.len() > 100 {
                return Err(WireError::invalid(
                    "questions.options",
                    "contains too many options",
                ));
            }
            for option in options {
                ensure_text(required_str(option, "label")?, "label", 1_024)?;
                ensure_text(
                    required_str(option, "description")?,
                    "description",
                    MAX_SHORT_TEXT_BYTES,
                )?;
            }
        }
        if !seen.insert(id.clone()) {
            return Err(WireError::invalid("questions.id", "must be unique"));
        }
        question_ids.push(id);
    }
    Ok((
        Some(thread_id),
        Some(turn_id),
        InteractionKind::ToolUserInput { question_ids },
    ))
}

fn mcp_elicitation(
    params: &Value,
) -> Result<(Option<String>, Option<String>, InteractionKind), WireError> {
    let thread_id = required_id(params, "threadId")?.to_owned();
    let turn_id = optional_str(params, "turnId", MAX_ID_BYTES)?.map(ToOwned::to_owned);
    required_id(params, "serverName")?;
    ensure_text(
        required_str(params, "message")?,
        "message",
        MAX_SHORT_TEXT_BYTES,
    )?;
    match required_str(params, "mode")? {
        "form" | "openai/form" => {
            let schema = params
                .get("requestedSchema")
                .ok_or_else(|| WireError::invalid("requestedSchema", "is required"))?;
            ensure_json(schema, "requestedSchema")?;
        }
        "url" => {
            required_id(params, "elicitationId")?;
            ensure_text(required_str(params, "url")?, "url", 8_192)?;
        }
        _ => return Err(WireError::invalid("mode", "is not supported")),
    }
    Ok((Some(thread_id), turn_id, InteractionKind::McpElicitation))
}

fn tool_prompt(params: &Value) -> String {
    let prompt = params
        .get("questions")
        .and_then(Value::as_array)
        .map(|questions| {
            questions
                .iter()
                .filter_map(|question| question.get("question").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .filter(|prompt| !prompt.is_empty() && prompt.len() <= MAX_SHORT_TEXT_BYTES);
    prompt.unwrap_or_else(|| "Codex requests user input".to_owned())
}

fn required_integer(value: &Value, key: &'static str) -> Result<i64, WireError> {
    value
        .get(key)
        .and_then(Value::as_i64)
        .ok_or_else(|| WireError::invalid(key, "must be an integer"))
}
