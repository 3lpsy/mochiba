use crate::{Gatehouse, ServerError};
use serde_json::Value;

/// Whether any stored document of `kind` satisfies `is_match`; deletes call it before tombstoning.
pub async fn is_any_document(
    server: &Gatehouse,
    kind: &str,
    mut is_match: impl FnMut(&Value) -> bool,
) -> Result<bool, ServerError> {
    let mut after = None;
    loop {
        let page = server.store.list_page(kind, after.as_deref(), 100).await?;
        if page
            .documents
            .iter()
            .any(|document| is_match(&document.value))
        {
            return Ok(true);
        }
        after = page.next;
        if after.is_none() {
            return Ok(false);
        }
    }
}

/// Whether `value`, at any depth, has a field named in `keys` that equals `id` or lists it.
pub fn is_named(value: &Value, keys: &[&str], id: &str) -> bool {
    match value {
        Value::Object(fields) => fields.iter().any(|(key, field)| {
            (keys.contains(&key.as_str()) && is_id(field, id)) || is_named(field, keys, id)
        }),
        Value::Array(items) => items.iter().any(|item| is_named(item, keys, id)),
        _ => false,
    }
}

fn is_id(value: &Value, id: &str) -> bool {
    match value {
        Value::String(text) => text == id,
        Value::Array(items) => items.iter().any(|item| item.as_str() == Some(id)),
        _ => false,
    }
}

/// A session that has not reached a terminal status still holds what it was started with.
pub fn is_live_session(session: &Value) -> bool {
    !matches!(
        session.get("status").and_then(Value::as_str),
        Some("completed" | "failed" | "stopped" | "reconciliation_required")
    )
}

#[cfg(test)]
mod tests {
    use super::is_named;
    use serde_json::json;

    #[test]
    fn names_are_found_at_any_depth_as_values_or_list_members() {
        let value = json!({"a": [{"credential_id": "one"}], "b": {"allowed_profiles": ["two"]}});
        assert!(is_named(&value, &["credential_id"], "one"));
        assert!(is_named(&value, &["allowed_profiles"], "two"));
        assert!(!is_named(&value, &["credential_id"], "two"));
        assert!(!is_named(&value, &["label"], "one"));
    }
}
