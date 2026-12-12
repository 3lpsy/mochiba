use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use gatehouse_wire::{EgressTrafficDecision, EgressTrafficEvent, ServiceProtocol};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncReadExt};
use uuid::Uuid;

use super::redact::{sanitize_telemetry_host, sanitize_telemetry_reason};
use crate::{EgressEngine, EgressError, EgressSessionContext};

const MAX_REQUEST_HEAD_BYTES: usize = 32 * 1024;
const HEAD_READ_TIMEOUT: Duration = Duration::from_secs(15);

pub(super) struct ReadHead {
    pub(super) head_bytes: Vec<u8>,
    pub(super) leftover: Vec<u8>,
}

pub(super) async fn read_http_head<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<ReadHead, EgressError> {
    tokio::time::timeout(HEAD_READ_TIMEOUT, read_http_head_inner(stream))
        .await
        .map_err(|_| EgressError::InvalidRequest("proxy request header read timed out".into()))?
}

async fn read_http_head_inner<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<ReadHead, EgressError> {
    let mut buf = Vec::with_capacity(512);
    let mut tmp = [0_u8; 1024];
    let end = loop {
        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break pos + 4;
        }
        if buf.len() >= MAX_REQUEST_HEAD_BYTES {
            return Err(EgressError::InvalidRequest(
                "proxy request header exceeds 32 KiB".into(),
            ));
        }
        let n = stream.read(&mut tmp).await?;
        if n == 0 {
            return Err(EgressError::InvalidRequest(
                "EOF while reading proxy request".into(),
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };
    let leftover = buf.split_off(end);
    Ok(ReadHead {
        head_bytes: buf,
        leftover,
    })
}

pub(crate) fn is_proxy_auth_valid(headers: &[httparse::Header<'_>], expected: &str) -> bool {
    let expected_header = format!("Basic {}", STANDARD.encode(expected.as_bytes()));
    for h in headers {
        if h.name.eq_ignore_ascii_case("proxy-authorization") {
            let actual = std::str::from_utf8(h.value).unwrap_or("").trim();
            return bool::from(actual.as_bytes().ct_eq(expected_header.as_bytes()));
        }
    }
    false
}

pub(crate) fn parse_connect_authority(raw: &str) -> Option<(String, u16)> {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let (ip, after) = rest.split_once(']')?;
        let port = after.strip_prefix(':')?.parse::<u16>().ok()?;
        (port > 0).then(|| (ip.to_ascii_lowercase(), port))
    } else {
        let (host, port_str) = trimmed.rsplit_once(':')?;
        let port = port_str.parse::<u16>().ok()?;
        (!host.is_empty() && port > 0).then(|| (host.to_ascii_lowercase(), port))
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn emit_connect_event(
    engine: &EgressEngine,
    ctx: &EgressSessionContext,
    host: &str,
    port: u16,
    decision: EgressTrafficDecision,
    matched_rule_id: Option<String>,
    matched_rule_label: Option<String>,
    bytes_sent: u64,
    bytes_received: u64,
    started: Instant,
    reason: Option<String>,
) {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(1, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    engine
        .sink()
        .record(EgressTrafficEvent {
            event_id: Uuid::now_v7().to_string(),
            session_id: ctx.session_id,
            timestamp_unix_ms: ts.max(1),
            host: sanitize_telemetry_host(host),
            port: port.max(1),
            protocol: ServiceProtocol::Https,
            method: Some("CONNECT".into()),
            path: None,
            decision,
            matched_rule_id,
            matched_rule_label,
            credential_slot: None,
            status_code: None,
            bytes_sent,
            bytes_received,
            latency_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            reason: sanitize_telemetry_reason(reason),
            ssh_user: None,
            ssh_key_fingerprint: None,
            placement: ctx.placement,
        })
        .await;
}
