use std::collections::{BTreeMap, BTreeSet};

use gatehouse_wire::ApprovalDecision;
use serde_json::{Map, Value, json};

use crate::validation::{MAX_TEXT_BYTES, ensure_json, ensure_text};
use crate::{InteractionKind, WireError};

pub fn approval_result(
    kind: &InteractionKind,
    decision: ApprovalDecision,
) -> Result<Value, WireError> {
    let (accepted, scope) = match decision {
        ApprovalDecision::AllowOnce => (true, "turn"),
        ApprovalDecision::AllowSession => (true, "session"),
        ApprovalDecision::Deny => (false, "turn"),
    };
    match kind {
        InteractionKind::CommandApproval | InteractionKind::FileApproval => Ok(json!({
            "decision": if accepted {
                if scope == "session" { "acceptForSession" } else { "accept" }
            } else {
                "decline"
            }
        })),
        InteractionKind::PermissionApproval { requested } => Ok(json!({
            "permissions": if accepted { requested.clone() } else { json!({}) },
            "scope": scope
        })),
        _ => Err(WireError::invalid(
            "decision",
            "does not answer this request type",
        )),
    }
}

pub fn user_input_result(question_ids: &[String], value: &str) -> Result<Value, WireError> {
    ensure_text(value, "value", MAX_TEXT_BYTES)?;
    if question_ids.is_empty() || question_ids.len() > 3 {
        return Err(WireError::invalid(
            "question_ids",
            "must contain one to three ids",
        ));
    }
    let answers = if question_ids.len() == 1 {
        BTreeMap::from([(question_ids[0].clone(), vec![value.to_owned()])])
    } else {
        parse_multi_answers(question_ids, value)?
    };
    let answers = answers
        .into_iter()
        .map(|(id, answers)| (id, json!({"answers": answers})))
        .collect::<Map<_, _>>();
    Ok(json!({"answers": answers}))
}

fn parse_multi_answers(
    question_ids: &[String],
    value: &str,
) -> Result<BTreeMap<String, Vec<String>>, WireError> {
    let supplied: BTreeMap<String, Vec<String>> = serde_json::from_str(value)?;
    let expected = question_ids.iter().cloned().collect::<BTreeSet<_>>();
    let actual = supplied.keys().cloned().collect::<BTreeSet<_>>();
    if expected != actual || supplied.values().any(Vec::is_empty) {
        return Err(WireError::invalid(
            "value",
            "must answer each requested question exactly once",
        ));
    }
    for answer in supplied.values().flatten() {
        ensure_text(answer, "value.answers", MAX_TEXT_BYTES)?;
    }
    Ok(supplied)
}

pub fn mcp_input_result(value: &str) -> Result<Value, WireError> {
    ensure_text(value, "value", MAX_TEXT_BYTES)?;
    let supplied: Value = serde_json::from_str(value)?;
    if let Some(action) = supplied.get("action").and_then(Value::as_str) {
        if !matches!(action, "accept" | "decline" | "cancel") {
            return Err(WireError::invalid("action", "is not supported"));
        }
        ensure_json(&supplied, "value")?;
        return Ok(supplied);
    }
    if !supplied.is_object() {
        return Err(WireError::invalid("value", "must be a JSON object"));
    }
    Ok(json!({"action": "accept", "content": supplied}))
}
