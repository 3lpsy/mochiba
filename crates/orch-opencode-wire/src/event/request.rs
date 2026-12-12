use serde_json::Value;

use super::types::{QuestionRequest, SessionError};
use crate::OpenCodeWireError;
use crate::limits::{MAX_ID_BYTES, MAX_ITEMS, MAX_KIND_BYTES, MAX_SHORT_TEXT_BYTES};
use crate::validation::{ensure_id, ensure_text, object, required_string};

pub(super) fn decode_question(properties: &Value) -> Result<QuestionRequest, OpenCodeWireError> {
    let properties = object(properties, "properties")?;
    let id = properties
        .get("id")
        .or_else(|| properties.get("requestID"))
        .and_then(Value::as_str)
        .ok_or_else(|| OpenCodeWireError::invalid("properties.id", "must be a string"))?;
    let session_id = required_string(
        properties,
        "sessionID",
        "properties.sessionID",
        MAX_ID_BYTES,
    )?;
    ensure_id(id, "properties.id", "que")?;
    ensure_id(session_id, "properties.sessionID", "ses")?;
    let questions = properties
        .get("questions")
        .and_then(Value::as_array)
        .ok_or_else(|| OpenCodeWireError::invalid("properties.questions", "must be an array"))?;
    if questions.is_empty() || questions.len() > 16 {
        return Err(OpenCodeWireError::invalid(
            "properties.questions",
            "must contain between 1 and 16 questions",
        ));
    }
    let mut prompts = Vec::with_capacity(questions.len());
    for (index, question) in questions.iter().enumerate() {
        let question = object(question, &format!("properties.questions[{index}]"))?;
        let header = required_string(
            question,
            "header",
            &format!("properties.questions[{index}].header"),
            128,
        )?;
        let text = required_string(
            question,
            "question",
            &format!("properties.questions[{index}].question"),
            MAX_SHORT_TEXT_BYTES,
        )?;
        let options = decode_options(question.get("options"), index)?;
        let suffix = if options.is_empty() {
            String::new()
        } else {
            format!(" [{}]", options.join("; "))
        };
        prompts.push(format!("{header}: {text}{suffix}"));
    }
    let prompt = prompts.join("\n");
    ensure_text(&prompt, "question.prompt", MAX_SHORT_TEXT_BYTES)?;
    Ok(QuestionRequest {
        id: id.to_owned(),
        session_id: session_id.to_owned(),
        prompt,
        answer_count: questions.len(),
    })
}

fn decode_options(
    value: Option<&Value>,
    question: usize,
) -> Result<Vec<String>, OpenCodeWireError> {
    let Some(values) = value.and_then(Value::as_array) else {
        return Err(OpenCodeWireError::invalid(
            format!("properties.questions[{question}].options"),
            "must be an array",
        ));
    };
    if values.len() > MAX_ITEMS {
        return Err(OpenCodeWireError::invalid(
            format!("properties.questions[{question}].options"),
            "has too many items",
        ));
    }
    values
        .iter()
        .enumerate()
        .map(|(index, option)| {
            let option = object(
                option,
                &format!("properties.questions[{question}].options[{index}]"),
            )?;
            required_string(
                option,
                "label",
                &format!("properties.questions[{question}].options[{index}].label"),
                512,
            )
            .map(ToOwned::to_owned)
        })
        .collect()
}

pub(super) fn decode_session_error(properties: &Value) -> Result<SessionError, OpenCodeWireError> {
    let object = object(properties, "properties")?;
    let session_id = match object.get("sessionID") {
        Some(Value::String(value)) => {
            ensure_id(value, "properties.sessionID", "ses")?;
            Some(value.clone())
        }
        None | Some(Value::Null) => None,
        Some(_) => {
            return Err(OpenCodeWireError::invalid(
                "properties.sessionID",
                "must be a string",
            ));
        }
    };
    let error = object.get("error").unwrap_or(&Value::Null);
    let code = error
        .get("name")
        .or_else(|| error.get("_tag"))
        .or_else(|| error.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("session_error")
        .to_owned();
    ensure_text(&code, "properties.error.name", MAX_KIND_BYTES)?;
    let message = error
        .get("message")
        .or_else(|| error.get("data").and_then(|data| data.get("message")))
        .and_then(Value::as_str)
        .unwrap_or("OpenCode session failed")
        .to_owned();
    ensure_text(&message, "properties.error.message", MAX_SHORT_TEXT_BYTES)?;
    let is_retryable = code.contains("API") || code.contains("Unknown");
    Ok(SessionError {
        session_id,
        code,
        message,
        is_retryable,
    })
}
