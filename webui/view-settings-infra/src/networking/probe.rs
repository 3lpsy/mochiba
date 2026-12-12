//! Quick-paste probe parser and canonical path normalization for the dry-run policy simulator.

use gatehouse_wire::{HttpMethod, ServiceProtocol};

/// Result of parsing a quick-paste HTTP, WebSocket, or Git SSH probe line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedProbe {
    pub host: String,
    pub port: u16,
    pub protocol: ServiceProtocol,
    pub method: Option<HttpMethod>,
    pub path: Option<String>,
    pub ssh_user: Option<String>,
}

/// Parses quick-paste inputs like `POST https://api.github.com/repos/org/repo/pulls` or `git@git.example.com:org/repo`.
pub fn parse_quick_probe(raw: &str) -> Result<ParsedProbe, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Paste an HTTP request, URL, or Git SSH remote.".into());
    }
    if let Some((left, rest)) = trimmed.split_once('@')
        && !left.contains("://")
        && !left.contains(' ')
        && let Some((host_port, _repo)) = rest.split_once(':')
    {
        let (host, port) = split_host_port(host_port, 22)?;
        return Ok(ParsedProbe {
            host,
            port,
            protocol: ServiceProtocol::GitSsh,
            method: None,
            path: None,
            ssh_user: Some(left.to_owned()),
        });
    }
    let (method, url_str) = match trimmed.split_once(char::is_whitespace) {
        Some((tok, rest)) if tok.parse::<HttpMethod>().is_ok() => {
            (Some(tok.parse::<HttpMethod>().unwrap()), rest.trim())
        }
        _ => (None, trimmed),
    };
    let (scheme, after) = url_str.split_once("://").ok_or_else(|| {
        "Include a scheme (https://, http://, wss://, ssh://) or git@host:repo.".to_owned()
    })?;
    let (protocol, default_port) = match scheme.to_ascii_lowercase().as_str() {
        "https" => (ServiceProtocol::Https, 443),
        "http" => (ServiceProtocol::Http, 80),
        "wss" => (ServiceProtocol::Wss, 443),
        "ws" => (ServiceProtocol::Ws, 80),
        "socks5" => (ServiceProtocol::Socks5, 1080),
        "ssh" => (ServiceProtocol::GitSsh, 22),
        _ => return Err(format!("Unsupported scheme '{scheme}'.")),
    };
    let (authority, path_part) = match after.find('/') {
        Some(idx) => (&after[..idx], Some(&after[idx..])),
        None => (after, None),
    };
    let (ssh_user, host_port) = match authority.split_once('@') {
        Some((user, hp)) => (Some(user.to_owned()), hp),
        None => (None, authority),
    };
    let (host, port) = split_host_port(host_port, default_port)?;
    let path = if protocol == ServiceProtocol::GitSsh {
        None
    } else {
        let stripped = path_part
            .unwrap_or("/")
            .split(['?', '#'])
            .next()
            .unwrap_or("/");
        Some(if stripped.is_empty() {
            "/".into()
        } else {
            stripped.to_owned()
        })
    };
    let method = if matches!(protocol, ServiceProtocol::Http | ServiceProtocol::Https) {
        method.or(Some(HttpMethod::Get))
    } else {
        method
    };
    Ok(ParsedProbe {
        host,
        port,
        protocol,
        method,
        path,
        ssh_user,
    })
}

fn split_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (ip, after) = rest.split_once(']').ok_or("Invalid IPv6 host literal.")?;
        let port = match after.strip_prefix(':') {
            Some(p) => p.parse::<u16>().map_err(|_| "Invalid port number.")?,
            None => default_port,
        };
        return Ok((ip.to_ascii_lowercase(), port));
    }
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => {
            (h, p.parse::<u16>().map_err(|_| "Invalid port number.")?)
        }
        _ => (authority, default_port),
    };
    let host = host.trim().to_ascii_lowercase();
    if host.is_empty() || port == 0 {
        return Err("Enter a valid host and nonzero port.".into());
    }
    Ok((host, port))
}

/// Canonicalizes an L7 HTTP path matching engine normalization rules ("check what you forward").
pub fn canonicalize_probe_path(raw: &str) -> Result<String, &'static str> {
    if !raw.starts_with('/') || raw.len() > 8192 {
        return Err("Path must start with '/' and be at most 8192 bytes.");
    }
    if raw.bytes().any(|b| !(0x21..=0x7e).contains(&b)) || raw.contains(['\\', ';', '?', '#']) {
        return Err(
            "Path contains forbidden control, space, backslash, semicolon, query, or fragment bytes.",
        );
    }
    let lower = raw.to_ascii_lowercase();
    if lower.contains("%5c") || lower.contains("%25") || lower.contains("%00") {
        return Err("Path contains forbidden percent-encoded escape sequence.");
    }
    let mut segments = Vec::new();
    for seg in raw.split('/') {
        if seg.is_empty() {
            continue;
        }
        let decoded = percent_decode_ascii(seg);
        if seg == "." || seg == ".." || decoded == "." || decoded == ".." {
            return Err("Path traversal segments '.' and '..' are rejected.");
        }
        if decoded.split('/').any(|part| part == "." || part == "..") {
            return Err("Encoded slash path traversal is rejected.");
        }
        segments.push(seg);
    }
    Ok(format!("/{}", segments.join("/")))
}

pub(super) fn percent_decode_ascii(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hi = (bytes[i + 1] as char).to_digit(16);
            let lo = (bytes[i + 2] as char).to_digit(16);
            if let (Some(h), Some(l)) = (hi, lo)
                && let Ok(byte) = u8::try_from((h << 4) | l)
            {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
