use std::net::IpAddr;
use std::time::Instant;

use bytes::Bytes;
use gatehouse_wire::{
    DestinationPattern, EgressAction, EgressMatch, EgressRule, EgressTrafficDecision,
    EgressTrafficEvent, ServiceProtocol,
};
use http::{Request, Response, StatusCode, Version};
use http_body_util::{BodyExt, Full, combinators::BoxBody};
use uuid::Uuid;

use super::forward::ForwardTarget;
use super::redact::{
    sanitize_telemetry_host, sanitize_telemetry_method, sanitize_telemetry_reason,
};
use crate::{EgressEngine, EgressError, EgressSessionContext};

/// Validates HTTP/1.1 `Host` and HTTP/2 `:authority` against CONNECT `host:port`.
pub fn ensure_authority_consistent<B>(
    req: &Request<B>,
    target: &ForwardTarget,
) -> Result<(), StatusCode> {
    let default_port = if target.is_tls { 443 } else { 80 };
    let host_header = req
        .headers()
        .get(http::header::HOST)
        .and_then(|v| v.to_str().ok());
    let uri_authority = req.uri().authority().map(http::uri::Authority::as_str);

    if req.version() == Version::HTTP_2 {
        let Some(auth) = uri_authority else {
            return Err(StatusCode::BAD_REQUEST);
        };
        if !is_authority_match(auth, &target.host, target.port, default_port) {
            return Err(StatusCode::MISDIRECTED_REQUEST);
        }
        if let Some(h) = host_header
            && !is_authority_match(h, &target.host, target.port, default_port)
        {
            return Err(StatusCode::MISDIRECTED_REQUEST);
        }
        return Ok(());
    }

    if let Some(h) = host_header {
        if !is_authority_match(h, &target.host, target.port, default_port) {
            return Err(StatusCode::MISDIRECTED_REQUEST);
        }
    } else if let Some(auth) = uri_authority {
        if !is_authority_match(auth, &target.host, target.port, default_port) {
            return Err(StatusCode::MISDIRECTED_REQUEST);
        }
    } else {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(())
}

fn is_authority_match(
    raw: &str,
    expected_host: &str,
    expected_port: u16,
    default_port: u16,
) -> bool {
    let trimmed = raw.trim();
    let (h, p) = if let Some(rest) = trimmed.strip_prefix('[') {
        let Some((ip, after)) = rest.split_once(']') else {
            return false;
        };
        let port = match after.strip_prefix(':') {
            Some(ps) => match ps.parse::<u16>() {
                Ok(v) => v,
                Err(_) => return false,
            },
            None if after.is_empty() => default_port,
            None => return false,
        };
        (ip, port)
    } else if let Some((host, ps)) = trimmed.rsplit_once(':') {
        match ps.parse::<u16>() {
            Ok(v) => (host, v),
            Err(_) => return false,
        }
    } else {
        (trimmed, default_port)
    };
    h.eq_ignore_ascii_case(expected_host) && p == expected_port
}

/// Persists an `AllowSession` prompt verdict into the session's live compiled policy.
pub(crate) async fn install_session_allow_rule(
    ctx: &EgressSessionContext,
    host: &str,
    port: u16,
    protocol: ServiceProtocol,
) {
    let destination = match host.parse::<IpAddr>() {
        Ok(address) => DestinationPattern::Ip { address },
        Err(_) => DestinationPattern::Host {
            name: host.to_ascii_lowercase(),
        },
    };
    let safe_host: String = host
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                b as char
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    let proto_tag = format!("{protocol:?}").to_ascii_lowercase();
    let rule = EgressRule {
        id: format!("prompt-allow-{proto_tag}-{safe_host}-{port}"),
        label: format!("Session prompt allow {host}:{port}"),
        enabled: true,
        matcher: EgressMatch {
            destination,
            protocol,
            ports: vec![port],
            methods: Vec::new(),
            paths: Vec::new(),
            git_ssh: None,
        },
        action: EgressAction::Allow,
        upstream_ca_pem: None,
        upstream_proxy: None,
    };
    let _ = ctx.policy.write().await.add_session_rule(rule);
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn record_http_event(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    target: &ForwardTarget,
    protocol: ServiceProtocol,
    method: Option<&str>,
    path: Option<String>,
    decision: EgressTrafficDecision,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    credential_slot: Option<String>,
    status_code: Option<u16>,
    bytes_sent: u64,
    bytes_received: u64,
    started: Instant,
    reason: Option<String>,
) {
    let latency = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let event = build_http_event(
        ctx,
        target,
        protocol,
        method,
        path,
        decision,
        matched_rule_id,
        matched_rule_label,
        credential_slot,
        status_code,
        bytes_sent,
        bytes_received,
        latency,
        reason,
    );
    engine.sink().record(event).await;
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_http_event(
    ctx: &EgressSessionContext,
    target: &ForwardTarget,
    protocol: ServiceProtocol,
    method: Option<&str>,
    path: Option<String>,
    decision: EgressTrafficDecision,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    credential_slot: Option<String>,
    status_code: Option<u16>,
    bytes_sent: u64,
    bytes_received: u64,
    latency_ms: u64,
    reason: Option<String>,
) -> EgressTrafficEvent {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    EgressTrafficEvent {
        event_id: Uuid::now_v7().to_string(),
        session_id: ctx.session_id,
        timestamp_unix_ms: ts.max(1),
        host: sanitize_telemetry_host(&target.host),
        port: target.port.max(1),
        protocol,
        method: method.and_then(sanitize_telemetry_method),
        path: path.filter(|p| p.starts_with('/')),
        decision,
        matched_rule_id,
        matched_rule_label,
        credential_slot,
        status_code,
        bytes_sent,
        bytes_received,
        latency_ms,
        reason: sanitize_telemetry_reason(reason),
        ssh_user: None,
        ssh_key_fingerprint: None,
        placement: ctx.placement,
    }
}

pub(super) fn simple_response(
    status: StatusCode,
    msg: &str,
) -> Response<BoxBody<Bytes, EgressError>> {
    Response::builder()
        .status(status)
        .header(http::header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .body(
            Full::new(Bytes::from(msg.to_owned()))
                .map_err(|e| match e {})
                .boxed(),
        )
        .expect("valid error response")
}

pub(super) fn replace_bytes(haystack: &[u8], needle: &[u8], replacement: &[u8]) -> Vec<u8> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return haystack.to_vec();
    }
    let mut out = Vec::with_capacity(haystack.len());
    let mut i = 0;
    while i < haystack.len() {
        if haystack[i..].starts_with(needle) {
            out.extend_from_slice(replacement);
            i += needle.len();
        } else {
            out.push(haystack[i]);
            i += 1;
        }
    }
    out
}
