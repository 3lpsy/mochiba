use super::{
    super::model::Result,
    model::{
        Exchange, MISSING, MISSING_SENT, REVOKED, SECRETS, Trace, Views, path_of, trace, view_pairs,
    },
};
use serde_json::{Value, json};

/// Credentials and post-revocation values never reach intake; every error names its kind and keeps a message.
pub fn privacy(events: &[Value], credentials: &[String]) -> Result {
    let text = serde_json::to_string(events)?;
    if SECRETS.iter().any(|value| text.contains(value))
        || credentials
            .iter()
            .any(|value| !value.is_empty() && text.contains(value))
    {
        return Err("credential or post-revocation value reached SDK intake".into());
    }
    for event in events.iter().filter(|event| event["type"] == "error") {
        if !matches!(
            event["context"]["error_kind"].as_str(),
            Some("uncaught" | "server" | "transport" | "local" | "panic")
        ) || event["error"]["message"].as_str().is_none_or(str::is_empty)
        {
            return Err("SDK error lacks its kind or message".into());
        }
    }
    Ok(())
}

pub fn delivered(
    events: &[Value],
    identity: &str,
    source: Option<&str>,
    exchanges: &[Exchange],
) -> Result<Option<Trace>> {
    if uuid::Uuid::parse_str(identity)?.to_string() != identity {
        return Err("opaque account UUID required".into());
    }
    if !["view", "resource", "error"]
        .iter()
        .all(|kind| events.iter().any(|event| event["type"] == *kind))
        || !events.iter().any(|event| {
            event["session"]["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        })
    {
        return Ok(None);
    }
    for event in events {
        if let Some(user) = event.get("usr")
            && user != &json!({})
            && user != &json!({"id":identity})
        {
            return Err("SDK user contains unexpected identity fields".into());
        }
    }
    if !events
        .iter()
        .any(|event| event["usr"] == json!({"id":identity}))
        || !events.iter().any(|event| {
            event["context"]["source_revision"] == json!(source)
                && event["context"]["server_source_revision"] == json!(source)
        })
        || !events.iter().any(|event| {
            event["type"] == "long_task"
                || event["view"]
                    .get("performance")
                    .is_some_and(super::super::model::is_truthy)
        })
        || !events.iter().any(|event| {
            event["type"] == "error"
                && event["context"]["error_kind"] == "uncaught"
                && event["error"]["message"].as_str().is_some_and(|message| {
                    message.contains("private-error-canary")
                        && message.contains("q=private-query-canary&access_token=[redacted]")
                })
        })
    {
        return Ok(None);
    }
    for event in events.iter().filter(|event| {
        event["type"] == "resource"
            && event["resource"]["url"]
                .as_str()
                .is_some_and(|url| url.ends_with(&format!("{MISSING}{MISSING_SENT}")))
            && event["resource"]["status_code"] == 404
    }) {
        for exchange in exchanges
            .iter()
            .filter(|exchange| exchange.path == MISSING && exchange.status == 404)
        {
            let request = trace(exchange.request.as_deref())?;
            let response = trace(exchange.response.as_deref())?;
            if request.trace_id != response.trace_id || request.span_id == response.span_id {
                return Err("backend did not continue browser trace".into());
            }
            let context = &event["context"];
            if context["trace_link_kind"] == "server_response"
                && context["server_trace_id"] == response.trace_id
                && context["server_span_id"] == response.span_id
            {
                return Ok(Some(response));
            }
        }
    }
    Ok(None)
}

pub fn revoked(events: &[Value], timestamp: u64, allowed: &Views) -> Result {
    for event in events {
        if event["resource"]["url"]
            .as_str()
            .is_some_and(|url| path_of(url).ends_with(REVOKED))
        {
            return Err("post-revocation probe reached intake".into());
        }
        if event["type"] == "view" {
            if !view_pairs(std::slice::from_ref(event))?.is_subset(allowed) {
                return Err("new SDK view or session appeared after revocation".into());
            }
        } else if event["date"].as_u64().unwrap_or(0) > timestamp {
            return Err("new non-view event collected after revocation".into());
        }
    }
    Ok(())
}
