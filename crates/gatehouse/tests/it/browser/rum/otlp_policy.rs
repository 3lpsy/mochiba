use gatehouse_trace_context::{DATABASE_QUERY, Operation};
use serde_json::Value;

pub const REQUEST_SPAN: &str = "http.request.handle";
pub const ERRORS: [&str; 5] = [
    "http.server_error",
    "http.body_error",
    "http.cancelled",
    "operation.failed",
    "operation.cancelled",
];

/// The server's named span vocabulary; a name is never data, so the oracle reads the product's.
pub fn is_name(name: &str) -> bool {
    name == REQUEST_SPAN || name == DATABASE_QUERY || Operation::is_name(name)
}

fn is_plain_id(value: &Value) -> bool {
    value.as_str().is_some_and(|v| {
        (1..=128).contains(&v.len())
            && v.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    })
}

fn is_integer_in(value: &Value, range: std::ops::RangeInclusive<i64>) -> bool {
    value.as_i64().is_some_and(|v| range.contains(&v))
}

/// Whether an exported attribute is one the server may send, in a shape that cannot carry
/// private text: fixed vocabularies, plain ids and bounded counts only.
pub fn is_allowed(key: &str, value: &Value) -> bool {
    match key {
        "http.request.method" => value.as_str().is_some_and(|v| {
            [
                "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "OTHER",
            ]
            .contains(&v)
        }),
        "http.route" => value.as_str().is_some_and(|v| {
            v == "unmatched"
                || (v.starts_with('/')
                    && v.len() <= 256
                    && v.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/_-.:{}*".contains(&b)))
        }),
        "http.response.status_code" => is_integer_in(value, 100..=599),
        "error.type" => value.as_str().is_some_and(|v| ERRORS.contains(&v)),
        "db.system.name" => value
            .as_str()
            .is_some_and(|v| ["postgresql", "sqlite"].contains(&v)),
        "gatehouse.actor_id" | "gatehouse.session_id" | "gatehouse.job" | "gatehouse.action" => {
            is_plain_id(value)
        }
        "gen_ai.request.model" => value.as_str().is_some_and(|v| {
            (1..=128).contains(&v.len())
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-/:".contains(&b))
        }),
        "gatehouse.destination" => value
            .as_str()
            .is_some_and(|v| Operation::DESTINATIONS.contains(&v)),
        "http.request.resend_count" => is_integer_in(value, 0..=16),
        "gatehouse.items" => is_integer_in(value, 0..=100_000),
        "process.exit.code" => is_integer_in(value, i64::from(i32::MIN)..=i64::from(i32::MAX)),
        "gatehouse.db.statements" => is_integer_in(value, 0..=i64::MAX),
        _ => false,
    }
}
