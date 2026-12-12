use opentelemetry::trace::TraceContextExt;
use opentelemetry::{Context, KeyValue};

/// The actor a request acts for: an id, never a name.
pub const ACTOR_ATTRIBUTE: &str = "gatehouse.actor_id";
/// The agent session a request or a unit addresses.
pub const SESSION_ATTRIBUTE: &str = "gatehouse.session_id";

/// Whether a value is an id and nothing else: short, and only letters, digits, `.`, `_`, `-`.
/// What does not pass is never attached to a span.
pub fn is_plain_id(value: &str) -> bool {
    (1..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

fn note(key: &'static str, value: &str) {
    if is_plain_id(value) {
        let context = Context::current();
        context
            .span()
            .set_attribute(KeyValue::new(key, value.to_owned()));
    }
}

/// Names the actor on the request's span and its log lines. Call it where the request's own
/// `tracing` span is current: the authenticating extractor.
pub fn note_actor(actor_id: &str) {
    tracing::Span::current().record("actor_id", actor_id);
    note(ACTOR_ATTRIBUTE, actor_id);
}

/// Names the session a request addresses, the same way.
pub fn note_session(session_id: &str) {
    tracing::Span::current().record("session_id", session_id);
    note(SESSION_ATTRIBUTE, session_id);
}
