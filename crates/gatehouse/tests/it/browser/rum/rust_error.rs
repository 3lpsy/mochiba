use super::{super::model::Result, checks};
use serde_json::{Value, json};

// Credentials the harness puts in its URL, message and warning; the loader must redact the first two.
pub const PRIVATE_FIELDS: [&str; 3] = [
    "private-rust-field-canary",
    "private-rust-message-canary",
    "private-rust-warning-canary",
];
pub const TARGET: &str = "gatehouse_rum_error_harness";

pub struct Callsite<'a> {
    pub client_source: Option<&'a str>,
    pub server_source: Option<&'a str>,
    pub file: &'a str,
    pub line: u64,
}

pub fn custom(events: &[Value]) -> Vec<&Value> {
    events
        .iter()
        .filter(|event| {
            event["type"] == "error"
                && (event["error"]["source"] == "custom"
                    || event["error"]["type"] == "RustClientError")
        })
        .collect()
}
pub fn one(
    events: &[Value],
    identity: &str,
    callsite: &Callsite<'_>,
    credentials: &[String],
) -> Result {
    let mut credentials = credentials.to_vec();
    credentials.extend(PRIVATE_FIELDS.iter().map(ToString::to_string));
    checks::privacy(events, &credentials)?;
    if events
        .iter()
        .any(|event| event["error"]["source"] == "console")
    {
        return Err("SDK console duplicate is not a Rust bridge proof".into());
    }
    if uuid::Uuid::parse_str(identity)?.to_string() != identity {
        return Err("real opaque browser identity required".into());
    }
    let errors = custom(events);
    if errors.len() != 1 {
        return Err("one authentic Rust ERROR event required".into());
    }
    let event = errors[0];
    // The loader sets each revision only when its binary has one.
    let mut context = json!({
        "error_kind": "server",
        "error_target": TARGET,
        "http_status": 503,
        "http_method": "POST",
        "url": "/api/v1/sessions/7/commands?after=c1&token=[redacted]",
        "route": "/api/v1/sessions/*/commands",
        "server_error": "session 7 is busy",
        "source_file": callsite.file,
        "source_line": callsite.line,
    });
    for (key, value) in [
        ("source_revision", callsite.client_source),
        ("server_source_revision", callsite.server_source),
    ] {
        if let Some(value) = value {
            context[key] = json!(value);
        }
    }
    let fingerprint = group(&json!([
        "server",
        "POST",
        "/api/v1/sessions/*/commands",
        503
    ]));
    let message = "POST /api/v1/sessions/7/commands failed with HTTP 503: session 7 is busy (password=[redacted])";
    // The SDK drops the loader's Rust frame, which is no URL; the callsite travels in the context.
    let head = format!("RustClientError: {message}");
    let stack = event["error"]["stack"].as_str().unwrap_or_default();
    // Names, not values, so a failure never prints what the event carried.
    let mut wrong: Vec<String> = context
        .as_object()
        .into_iter()
        .flatten()
        .chain(event["context"].as_object().into_iter().flatten())
        .filter(|(key, _)| event["context"][key.as_str()] != context[key.as_str()])
        .map(|(key, _)| format!("context.{key}"))
        .collect();
    for (name, is_right) in [
        ("usr", event["usr"] == json!({"id":identity})),
        (
            "session",
            event["session"]["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty()),
        ),
        ("source", event["error"]["source"] == "custom"),
        ("type", event["error"]["type"] == "RustClientError"),
        ("message", event["error"]["message"] == message),
        ("fingerprint", event["error"]["fingerprint"] == fingerprint),
        ("stack", stack.starts_with(&head)),
    ] {
        if !is_right {
            wrong.push(name.into());
        }
    }
    if !wrong.is_empty() {
        wrong.sort();
        wrong.dedup();
        return Err(format!("Rust event differs in {}", wrong.join(", ")).into());
    }
    Ok(())
}

// The loader's group: 64-bit FNV-1a over the JSON of the parts, so servers group by route, method and status.
fn group(parts: &Value) -> String {
    let hash = parts
        .to_string()
        .bytes()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
    format!("browser:{hash:016x}")
}
