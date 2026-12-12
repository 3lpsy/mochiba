use crate::{Id, WireError, identifier};
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OptionEntry {
    option_id: String,
    kind: String,
}
pub struct Permission {
    pub rpc_id: Id,
    pub summary: String,
    pub details: Value,
    allow: Option<String>,
    allow_always: Option<String>,
    deny: Option<String>,
    deny_always: Option<String>,
}
impl Permission {
    pub fn parse(rpc_id: Id, params: &Value) -> Result<Self, WireError> {
        let summary = params["toolCall"]["title"].as_str().ok_or(WireError)?;
        let options = params["options"].as_array().ok_or(WireError)?;
        if summary.is_empty() || summary.len() > 4096 || options.is_empty() || options.len() > 32 {
            return Err(WireError);
        }
        let mut allow = None;
        let mut allow_always = None;
        let mut deny = None;
        let mut deny_always = None;
        let mut ids = std::collections::BTreeSet::new();
        for option in options {
            let opt: OptionEntry = serde_json::from_value(option.clone()).map_err(|_| WireError)?;
            identifier(&opt.option_id)?;
            if !ids.insert(opt.option_id.clone()) {
                return Err(WireError);
            }
            match opt.kind.as_str() {
                "allow_once" => allow = Some(opt.option_id),
                "allow_always" => allow_always = Some(opt.option_id),
                "reject_once" => deny = Some(opt.option_id),
                "reject_always" => deny_always = Some(opt.option_id),
                _ => {}
            }
        }
        Ok(Self {
            rpc_id,
            summary: summary.into(),
            details: operation_details(&params["toolCall"], summary)?,
            allow,
            allow_always,
            deny,
            deny_always,
        })
    }
    pub fn result(&self, allowed: bool) -> Value {
        self.result_with_session(allowed, false)
    }
    pub fn result_with_session(&self, allowed: bool, allow_session: bool) -> Value {
        let selected = if allowed {
            if allow_session {
                self.allow_always.as_ref().or(self.allow.as_ref())
            } else {
                self.allow.as_ref()
            }
        } else {
            self.deny.as_ref().or(self.deny_always.as_ref())
        };
        selected.map_or_else(
            || json!({"outcome":{"outcome":"cancelled"}}),
            |id| json!({"outcome":{"outcome":"selected","optionId":id}}),
        )
    }
}

// Keep the operator-visible action and paths without copying arbitrary provider arguments.
fn operation_details(call: &Value, title: &str) -> Result<Value, WireError> {
    let mut details = serde_json::Map::new();
    details.insert("title".into(), json!(title));
    for key in ["toolCallId", "kind"] {
        if let Some(value) = call[key].as_str() {
            details.insert(key.into(), json!(identifier(value)?));
        }
    }
    if let Some(values) = call["locations"].as_array() {
        if values.len() > 32 {
            return Err(WireError);
        }
        let mut locations = Vec::with_capacity(values.len());
        for location in values {
            let path = location["path"].as_str().ok_or(WireError)?;
            if path.is_empty() || path.len() > 2048 || path.chars().any(char::is_control) {
                return Err(WireError);
            }
            let mut entry = json!({"path":path});
            if let Some(line) = location["line"].as_u64() {
                entry["line"] = json!(line);
            }
            locations.push(entry);
        }
        details.insert("locations".into(), Value::Array(locations));
    }
    Ok(Value::Object(details))
}
