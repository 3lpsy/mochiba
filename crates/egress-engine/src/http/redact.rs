use std::net::IpAddr;

use http::HeaderMap;

use crate::policy::is_canonical_hostname;

/// Strips query values and valueless tokens for telemetry, retaining only `k=` parameter names.
pub fn sanitize_path_for_telemetry(canonical_path: &str, query: Option<&str>) -> String {
    let base = truncate_no_control(canonical_path, 4096);
    let Some(q) = query.filter(|s| !s.is_empty()) else {
        return base;
    };
    let mut names = Vec::new();
    let mut total_len = base.len();
    for part in q.split('&').filter(|p| !p.is_empty()).take(64) {
        // Drop valueless tokens (?secret_token) so bare secrets never enter telemetry.
        let Some((name, _)) = part.split_once('=') else {
            continue;
        };
        if name.is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
            continue;
        }
        if total_len + 1 + name.len() > 8000 {
            break;
        }
        total_len += 1 + name.len();
        names.push(name);
    }
    if names.is_empty() {
        base
    } else {
        format!("{base}?{}", names.join("&"))
    }
}

/// Ensures a telemetry host satisfies `EgressTrafficEvent::ensure_valid`.
pub fn sanitize_telemetry_host(host: &str) -> String {
    let lower = host.trim().to_ascii_lowercase();
    if lower.parse::<IpAddr>().is_ok() || is_canonical_hostname(&lower) {
        lower
    } else {
        "invalid-host.local".to_owned()
    }
}

/// Ensures a telemetry HTTP method is uppercase ASCII and at most 16 bytes.
pub fn sanitize_telemetry_method(method: &str) -> Option<String> {
    let clean: String = method
        .bytes()
        .filter(u8::is_ascii_alphabetic)
        .take(16)
        .map(|b| b.to_ascii_uppercase() as char)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

/// Strips control characters and caps a telemetry reason to 512 bytes.
pub fn sanitize_telemetry_reason(reason: Option<String>) -> Option<String> {
    let raw = reason?;
    let clean = truncate_no_control(&raw, 512);
    (!clean.trim().is_empty()).then_some(clean)
}

/// Ensures a telemetry SSH username matches `is_ssh_username` rules.
pub fn sanitize_telemetry_ssh_user(user: Option<&str>) -> Option<String> {
    let u = user?;
    let valid = !u.is_empty()
        && u.len() <= 64
        && u.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
        && u.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    valid.then(|| u.to_owned())
}

fn truncate_no_control(value: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(value.len().min(max_bytes));
    for ch in value.chars() {
        if ch.is_control() {
            continue;
        }
        if out.len() + ch.len_utf8() > max_bytes {
            break;
        }
        out.push(ch);
    }
    out
}

/// Returns true for headers whose values must never be logged or leaked into telemetry.
pub fn is_sensitive_header(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-api-key"
            | "x-auth-token"
            | "api-key"
    ) || lower.starts_with("sec-websocket-")
}

/// Strips hop-by-hop headers (plus any headers nominated in `Connection`) before forwarding.
pub fn strip_hop_by_hop_headers(headers: &mut HeaderMap, preserve_upgrade: bool) {
    let nominated: Vec<String> = headers
        .get_all(http::header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|tok| tok.trim().to_ascii_lowercase())
        .filter(|tok| !tok.is_empty())
        .collect();
    for name in nominated {
        if preserve_upgrade && name == "upgrade" {
            continue;
        }
        headers.remove(name.as_str());
    }
    for static_hop in [
        "keep-alive",
        "proxy-authenticate",
        "proxy-authorization",
        "te",
        "trailers",
        "transfer-encoding",
    ] {
        headers.remove(static_hop);
    }
    if !preserve_upgrade {
        headers.remove(http::header::CONNECTION);
        headers.remove(http::header::UPGRADE);
    }
}
