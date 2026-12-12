use mochiba_state::ServerError;
use serde_json::Value;

const MAX_BODY_BYTES: usize = 4096;
const MAX_JSON_LEAF_BYTES: usize = 512;
const MAX_HEADER_BYTES: usize = 256;
const MAX_STEP_BYTES: usize = 16_384;
const MAX_JSON_DEPTH: usize = 4;

pub struct WebhookTemplateContext<'a> {
    pub event: Option<&'a str>,
    pub delivery_id: Option<&'a str>,
    pub raw_body: &'a [u8],
}

/// Renders all workflow steps in a single non-recursive pass with UTF-8-safe truncation.
pub fn render_webhook_steps(
    steps: &[String],
    ctx: &WebhookTemplateContext<'_>,
) -> Result<Vec<String>, ServerError> {
    let body_text = sanitize_and_truncate(&String::from_utf8_lossy(ctx.raw_body), MAX_BODY_BYTES);
    let parsed_json: Option<Value> = serde_json::from_slice(ctx.raw_body).ok();
    let event_text = ctx
        .event
        .map(|s| sanitize_and_truncate(s.trim(), MAX_HEADER_BYTES))
        .unwrap_or_default();
    let delivery_text = ctx
        .delivery_id
        .map(|s| sanitize_and_truncate(s.trim(), MAX_HEADER_BYTES))
        .unwrap_or_default();

    let mut rendered = Vec::with_capacity(steps.len());
    for step in steps {
        let expanded = render_single_step(
            step,
            &event_text,
            &delivery_text,
            &body_text,
            parsed_json.as_ref(),
        );
        if expanded.trim().is_empty() {
            return Err(ServerError::Invalid);
        }
        rendered.push(expanded);
    }
    Ok(rendered)
}

fn render_single_step(
    template: &str,
    event: &str,
    delivery_id: &str,
    body: &str,
    json: Option<&Value>,
) -> String {
    let mut output = String::with_capacity(template.len().min(MAX_STEP_BYTES));
    let mut cursor = 0usize;
    while cursor < template.len() {
        let rest = &template[cursor..];
        let Some(open) = rest.find("{{") else {
            push_sanitized(&mut output, rest, MAX_STEP_BYTES);
            break;
        };
        push_sanitized(&mut output, &rest[..open], MAX_STEP_BYTES);
        let after_open = &rest[open + 2..];
        let Some(close) = after_open.find("}}") else {
            push_sanitized(&mut output, &rest[open..], MAX_STEP_BYTES);
            break;
        };
        let token = after_open[..close].trim();
        let replacement = match token {
            "webhook.event" => Some(event.to_owned()),
            "webhook.delivery_id" => Some(delivery_id.to_owned()),
            "webhook.body" => Some(body.to_owned()),
            other => other
                .strip_prefix("webhook.json.")
                .map(|path| resolve_json_path(json, path)),
        };
        if let Some(value) = replacement {
            push_sanitized(&mut output, &value, MAX_STEP_BYTES);
        } else {
            // Preserve non-webhook braces untouched without re-scanning.
            push_sanitized(
                &mut output,
                &rest[open..open + 2 + close + 2],
                MAX_STEP_BYTES,
            );
        }
        cursor += open + 2 + close + 2;
        if output.len() >= MAX_STEP_BYTES {
            break;
        }
    }
    output
}

fn resolve_json_path(root: Option<&Value>, path: &str) -> String {
    let Some(mut current) = root else {
        return String::new();
    };
    let segments: Vec<&str> = path.split('.').collect();
    if segments.is_empty() || segments.len() > MAX_JSON_DEPTH {
        return String::new();
    }
    for segment in segments {
        if segment.is_empty()
            || !segment
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        {
            return String::new();
        }
        match current {
            Value::Object(map) => {
                let Some(next) = map.get(segment) else {
                    return String::new();
                };
                current = next;
            }
            Value::Array(items) => {
                let Ok(idx) = segment.parse::<usize>() else {
                    return String::new();
                };
                let Some(next) = items.get(idx) else {
                    return String::new();
                };
                current = next;
            }
            _ => return String::new(),
        }
    }
    let raw = match current {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other => other.to_string(),
    };
    sanitize_and_truncate(&raw, MAX_JSON_LEAF_BYTES)
}

fn sanitize_and_truncate(raw: &str, max_bytes: usize) -> String {
    let cleaned = if raw.contains('\0') {
        raw.replace('\0', "")
    } else {
        raw.to_owned()
    };
    if cleaned.len() <= max_bytes {
        return cleaned;
    }
    let cut = cleaned.floor_char_boundary(max_bytes);
    cleaned[..cut].to_owned()
}

fn push_sanitized(dst: &mut String, piece: &str, max_bytes: usize) {
    if dst.len() >= max_bytes {
        return;
    }
    let remaining = max_bytes - dst.len();
    let cleaned = sanitize_and_truncate(piece, remaining);
    dst.push_str(&cleaned);
}
