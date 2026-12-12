use serde_json::Value;

use crate::WireError;
use crate::validation::{
    MAX_SHORT_TEXT_BYTES, MAX_TEXT_BYTES, ensure_json, ensure_text, required_id, required_str,
};

#[derive(Debug, Clone, PartialEq)]
pub enum CodexNotification {
    TurnStarted(TurnLifecycle),
    TurnCompleted(TurnLifecycle),
    TextDelta {
        thread_id: String,
        provider_turn_id: String,
        text: String,
    },
    ReasoningDelta {
        thread_id: String,
        provider_turn_id: String,
        text: String,
    },
    ItemStarted(ItemLifecycle),
    ItemCompleted(ItemLifecycle),
    Usage(UsageUpdate),
    Error {
        thread_id: String,
        provider_turn_id: String,
        message: String,
        is_retryable: bool,
    },
    Unknown {
        method: String,
        params: Value,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct TurnLifecycle {
    pub thread_id: String,
    pub provider_turn_id: String,
    pub status: String,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ItemLifecycle {
    pub thread_id: String,
    pub provider_turn_id: String,
    pub item: Value,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageUpdate {
    pub thread_id: String,
    pub provider_turn_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub cache_read: Option<u64>,
    pub reasoning: Option<u64>,
}

impl CodexNotification {
    pub fn parse(method: String, params: Value) -> Result<Self, WireError> {
        ensure_text(&method, "method", 256)?;
        ensure_json(&params, "params")?;
        match method.as_str() {
            "turn/started" => {
                let turn = turn_lifecycle(&params)?;
                if turn.status != "inProgress" {
                    return Err(WireError::invalid("turn.status", "must be inProgress"));
                }
                Ok(Self::TurnStarted(turn))
            }
            "turn/completed" => {
                let turn = turn_lifecycle(&params)?;
                if !matches!(turn.status.as_str(), "completed" | "interrupted" | "failed") {
                    return Err(WireError::invalid("turn.status", "must be terminal"));
                }
                Ok(Self::TurnCompleted(turn))
            }
            "item/agentMessage/delta" => text_delta(&params, false),
            "item/reasoning/summaryTextDelta" | "item/reasoning/textDelta" => {
                text_delta(&params, true)
            }
            "item/started" => Ok(Self::ItemStarted(item_lifecycle(&params)?)),
            "item/completed" => Ok(Self::ItemCompleted(item_lifecycle(&params)?)),
            "thread/tokenUsage/updated" => Ok(Self::Usage(usage(&params)?)),
            "error" => error(&params),
            _ => Ok(Self::Unknown { method, params }),
        }
    }
}

fn thread_and_turn(params: &Value) -> Result<(String, String), WireError> {
    Ok((
        required_id(params, "threadId")?.to_owned(),
        required_id(params, "turnId")?.to_owned(),
    ))
}

fn turn_lifecycle(params: &Value) -> Result<TurnLifecycle, WireError> {
    let thread_id = required_id(params, "threadId")?.to_owned();
    let turn = params
        .get("turn")
        .ok_or_else(|| WireError::invalid("turn", "is required"))?;
    let provider_turn_id = required_id(turn, "id")?.to_owned();
    let status = required_str(turn, "status")?.to_owned();
    let error_message = turn
        .get("error")
        .filter(|error| !error.is_null())
        .and_then(|error| error.get("message"))
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    if let Some(message) = &error_message {
        ensure_text(message, "turn.error.message", MAX_SHORT_TEXT_BYTES)?;
    }
    Ok(TurnLifecycle {
        thread_id,
        provider_turn_id,
        status,
        error_message,
    })
}

fn text_delta(params: &Value, is_reasoning: bool) -> Result<CodexNotification, WireError> {
    let (thread_id, provider_turn_id) = thread_and_turn(params)?;
    let text = params
        .get("delta")
        .and_then(Value::as_str)
        .ok_or_else(|| WireError::invalid("delta", "must be a string"))?
        .to_owned();
    if text.len() > MAX_TEXT_BYTES || text.contains('\0') {
        return Err(WireError::invalid(
            "delta",
            "exceeds bounds or contains NUL",
        ));
    }
    if is_reasoning {
        Ok(CodexNotification::ReasoningDelta {
            thread_id,
            provider_turn_id,
            text,
        })
    } else {
        Ok(CodexNotification::TextDelta {
            thread_id,
            provider_turn_id,
            text,
        })
    }
}

fn item_lifecycle(params: &Value) -> Result<ItemLifecycle, WireError> {
    let (thread_id, provider_turn_id) = thread_and_turn(params)?;
    let item = params
        .get("item")
        .cloned()
        .ok_or_else(|| WireError::invalid("item", "is required"))?;
    ensure_json(&item, "item")?;
    required_id(&item, "id")?;
    required_str(&item, "type")?;
    Ok(ItemLifecycle {
        thread_id,
        provider_turn_id,
        item,
    })
}

fn usage(params: &Value) -> Result<UsageUpdate, WireError> {
    let (thread_id, provider_turn_id) = thread_and_turn(params)?;
    let total = params
        .pointer("/tokenUsage/total")
        .ok_or_else(|| WireError::invalid("tokenUsage.total", "is required"))?;
    let input_tokens = nonnegative(total, "inputTokens")?;
    let output_tokens = nonnegative(total, "outputTokens")?;
    Ok(UsageUpdate {
        thread_id,
        provider_turn_id,
        input_tokens,
        output_tokens,
        cache_read: total
            .get("cachedInputTokens")
            .map(|_| nonnegative(total, "cachedInputTokens"))
            .transpose()?,
        reasoning: total
            .get("reasoningOutputTokens")
            .map(|_| nonnegative(total, "reasoningOutputTokens"))
            .transpose()?,
    })
}

fn nonnegative(value: &Value, field: &'static str) -> Result<u64, WireError> {
    value
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| WireError::invalid(field, "must be a non-negative integer"))
}

fn error(params: &Value) -> Result<CodexNotification, WireError> {
    let (thread_id, provider_turn_id) = thread_and_turn(params)?;
    let message = params
        .pointer("/error/message")
        .and_then(Value::as_str)
        .ok_or_else(|| WireError::invalid("error.message", "must be a string"))?
        .to_owned();
    ensure_text(&message, "error.message", MAX_SHORT_TEXT_BYTES)?;
    let is_retryable = params
        .get("willRetry")
        .and_then(Value::as_bool)
        .ok_or_else(|| WireError::invalid("willRetry", "must be a boolean"))?;
    Ok(CodexNotification::Error {
        thread_id,
        provider_turn_id,
        message,
        is_retryable,
    })
}
