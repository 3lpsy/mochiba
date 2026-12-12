use crate::EgressError;
use gatehouse_wire::PathPattern;

const MAX_PATH_BYTES: usize = 8192;

/// Normalizes a request path into a canonical form for matching and upstream forwarding.
pub fn canonical_path(raw: &str) -> Result<String, EgressError> {
    if raw.is_empty() || !raw.starts_with('/') || raw.len() > MAX_PATH_BYTES {
        return Err(EgressError::InvalidRequest("invalid request path".into()));
    }
    let bytes = raw.as_bytes();
    for &b in bytes {
        if !b.is_ascii_graphic() || matches!(b, b'\\' | b';' | b'#' | b'?') {
            return Err(EgressError::InvalidRequest(
                "forbidden character in request path".into(),
            ));
        }
    }
    let mut normalized = String::with_capacity(raw.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%' {
            if i + 2 >= bytes.len() {
                return Err(EgressError::InvalidRequest(
                    "truncated percent-encoding in path".into(),
                ));
            }
            let hi = hex_val(bytes[i + 1])?;
            let lo = hex_val(bytes[i + 2])?;
            let decoded = (hi << 4) | lo;
            if decoded <= 0x1f
                || decoded == 0x7f
                || matches!(decoded, b'\\' | b'%' | b';' | b'?' | b'#')
            {
                return Err(EgressError::InvalidRequest(
                    "forbidden percent-encoded byte in path".into(),
                ));
            }
            if is_rfc3986_unreserved(decoded) {
                normalized.push(decoded as char);
            } else {
                normalized.push('%');
                normalized.push(hex_upper(hi));
                normalized.push(hex_upper(lo));
            }
            i += 3;
        } else if b == b'/' {
            if !normalized.ends_with('/') {
                normalized.push('/');
            }
            i += 1;
        } else {
            normalized.push(b as char);
            i += 1;
        }
    }
    validate_canonical_segments(&normalized)?;
    Ok(normalized)
}

/// Decodes `%2F` and remaining percent escapes as UTF-8 for dual-spelling deny checks.
pub fn fully_percent_decoded(canonical: &str) -> String {
    let bytes = canonical.as_bytes();
    let mut out = Vec::with_capacity(canonical.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Ok(hi), Ok(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            let decoded = (hi << 4) | lo;
            if decoded == b'/' {
                if out.last() != Some(&b'/') {
                    out.push(b'/');
                }
            } else {
                out.push(decoded);
            }
            i += 3;
            continue;
        }
        if bytes[i] == b'/' && out.last() == Some(&b'/') {
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Evaluates a `PathPattern` against a canonical (or decoded) path.
pub fn is_path_match(pattern: &PathPattern, path: &str, case_insensitive: bool) -> bool {
    match pattern {
        PathPattern::Exact { value } => eq_str(path, value, case_insensitive),
        PathPattern::Prefix { value } => is_prefix_match(value, path, case_insensitive),
        PathPattern::Glob { value } => is_glob_match(value, path, case_insensitive),
    }
}

fn validate_canonical_segments(path: &str) -> Result<(), EgressError> {
    let body = path.strip_prefix('/').unwrap_or(path);
    if body.is_empty() {
        return Ok(());
    }
    let segments: Vec<&str> = body.split('/').collect();
    let last_idx = segments.len().saturating_sub(1);
    for (idx, seg) in segments.iter().enumerate() {
        if seg.is_empty() && idx == last_idx {
            continue;
        }
        if *seg == "." || *seg == ".." {
            return Err(EgressError::InvalidRequest(
                "dot traversal segment in path".into(),
            ));
        }
        if seg.contains("%2F") {
            for sub in seg.split("%2F") {
                if sub.is_empty() || sub == "." || sub == ".." {
                    return Err(EgressError::InvalidRequest(
                        "encoded traversal sub-segment in path".into(),
                    ));
                }
            }
        }
    }
    Ok(())
}

fn is_prefix_match(prefix: &str, path: &str, case_insensitive: bool) -> bool {
    let trimmed = if prefix.len() > 1 {
        prefix.trim_end_matches('/')
    } else {
        prefix
    };
    if trimmed == "/" {
        return path.starts_with('/');
    }
    if path.len() < trimmed.len() {
        return false;
    }
    let Some((head, rest)) = path.split_at_checked(trimmed.len()) else {
        return false;
    };
    if !eq_str(head, trimmed, case_insensitive) {
        return false;
    }
    rest.is_empty() || rest.starts_with('/')
}

fn is_glob_match(pattern: &str, path: &str, case_insensitive: bool) -> bool {
    let pattern_parts: Vec<&str> = pattern.trim_start_matches('/').split('/').collect();
    let target_parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match_segments(&pattern_parts, &target_parts, case_insensitive)
}

fn match_segments(pat: &[&str], path: &[&str], case_insensitive: bool) -> bool {
    let n = path.len();
    let mut dp = vec![false; n + 1];
    dp[0] = true;
    for &p in pat {
        if p == "**" {
            for j in 1..=n {
                dp[j] = dp[j] || dp[j - 1];
            }
        } else {
            let mut next = vec![false; n + 1];
            for j in 0..n {
                if dp[j] && is_segment_glob_match(p, path[j], case_insensitive) {
                    next[j + 1] = true;
                }
            }
            dp = next;
        }
    }
    dp[n]
}

fn is_segment_glob_match(pat: &str, seg: &str, case_insensitive: bool) -> bool {
    let p = pat.as_bytes();
    let s = seg.as_bytes();
    let (mut pi, mut si) = (0, 0);
    let (mut star_p, mut star_s) = (None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == b'?' || eq_byte(p[pi], s[si], case_insensitive)) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_s = si;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_s += 1;
            si = star_s;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn eq_str(a: &str, b: &str, case_insensitive: bool) -> bool {
    if case_insensitive {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn eq_byte(a: u8, b: u8, case_insensitive: bool) -> bool {
    if case_insensitive {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

fn is_rfc3986_unreserved(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn hex_val(b: u8) -> Result<u8, EgressError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(EgressError::InvalidRequest(
            "invalid hex escape in path".into(),
        )),
    }
}

fn hex_upper(nibble: u8) -> char {
    match nibble {
        0..=9 => (b'0' + nibble) as char,
        10..=15 => (b'A' + (nibble - 10)) as char,
        _ => '0',
    }
}
