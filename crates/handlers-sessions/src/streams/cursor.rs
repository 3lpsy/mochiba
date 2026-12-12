use axum::http::HeaderMap;
use mochiba_state::ServerError;

const LAST_EVENT_ID: &str = "last-event-id";

/// Reads at most one UTF-8 `Last-Event-ID` header value, rejecting malformed duplicates.
pub(super) fn last_event_id_header(headers: &HeaderMap) -> Result<Option<&str>, ServerError> {
    let mut values = headers.get_all(LAST_EVENT_ID).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(ServerError::Invalid);
    }
    first.to_str().map(Some).map_err(|_| ServerError::Invalid)
}

/// Parses composite session `Last-Event-ID` (`e:<u64>,m:<u64>`, `e:<u64>`, or `<u64>`).
pub(super) fn parse_session_last_event_id(
    raw: &str,
) -> Result<(Option<u64>, Option<u64>), ServerError> {
    if raw.is_empty() {
        return Err(ServerError::Invalid);
    }
    if let Some((ev_part, msg_part)) = raw.split_once(',') {
        if msg_part.contains(',') {
            return Err(ServerError::Invalid);
        }
        let ev = ev_part
            .strip_prefix("e:")
            .ok_or(ServerError::Invalid)
            .and_then(parse_strict_u64)?;
        let msg = msg_part
            .strip_prefix("m:")
            .ok_or(ServerError::Invalid)
            .and_then(parse_strict_u64)?;
        return Ok((Some(ev), Some(msg)));
    }
    if let Some(ev_str) = raw.strip_prefix("e:") {
        return Ok((Some(parse_strict_u64(ev_str)?), None));
    }
    Ok((Some(parse_strict_u64(raw)?), None))
}

pub(super) fn format_session_event_id(event_seq: u64, message_seq: u64) -> String {
    format!("e:{event_seq},m:{message_seq}")
}

/// Parses terminal `Last-Event-ID` as a strict unsigned decimal sequence number.
pub(super) fn parse_terminal_last_event_id(raw: &str) -> Result<u64, ServerError> {
    parse_strict_u64(raw)
}

fn parse_strict_u64(raw: &str) -> Result<u64, ServerError> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ServerError::Invalid);
    }
    raw.parse::<u64>().map_err(|_| ServerError::Invalid)
}
