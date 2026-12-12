use gatehouse_wire::{EgressTrafficDecision, EgressTrafficEvent, SessionId};

use crate::GlobalTrafficFilter;

/// Named SSE events emitted by session and global egress traffic streams.
pub const EGRESS_STREAM_EVENTS: &[&str] = &["egress_traffic", "traffic", "resync", "revoked"];

/// Typed items emitted on a session or global live egress traffic SSE stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EgressStreamItem {
    Traffic(Box<EgressTrafficEvent>),
    Resync,
    Revoked,
}

fn decision_query_value(decision: EgressTrafficDecision) -> &'static str {
    match decision {
        EgressTrafficDecision::Allowed => "allowed",
        EgressTrafficDecision::Denied => "denied",
        EgressTrafficDecision::Prompted => "prompted",
        EgressTrafficDecision::Injected => "injected",
        EgressTrafficDecision::Scrubbed => "scrubbed",
        EgressTrafficDecision::PlaceholderLeakBlocked => "placeholder_leak_blocked",
        EgressTrafficDecision::GitSshSigned => "git_ssh_signed",
        EgressTrafficDecision::GitSshDenied => "git_ssh_denied",
    }
}

/// Builds the session-scoped live egress traffic SSE URL with optional resume cursor.
pub fn session_network_stream_url(session_id: SessionId, after_event_id: Option<&str>) -> String {
    let base = format!("/api/v1/sessions/{session_id}/network/stream");
    match after_event_id.map(str::trim).filter(|id| !id.is_empty()) {
        Some(cursor) => {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("after", cursor)
                .finish();
            format!("{base}?{query}")
        }
        None => base,
    }
}

/// Builds the admin global live egress traffic SSE URL with optional server-side filters.
pub fn global_network_traffic_stream_url(filters: &GlobalTrafficFilter) -> String {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    if let Some(cursor) = filters
        .after_event_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        serializer.append_pair("after", cursor);
    }
    if let Some(session_id) = filters.session_id {
        serializer.append_pair("session_id", &session_id.to_string());
    }
    if let Some(machine_id) = filters
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        serializer.append_pair("machine_id", machine_id);
    }
    if let Some(host) = filters
        .host
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        serializer.append_pair("host", host);
    }
    if let Some(decision) = filters.decision {
        serializer.append_pair("decision", decision_query_value(decision));
    }
    let query = serializer.finish();
    if query.is_empty() {
        "/api/v1/network/traffic/stream".to_owned()
    } else {
        format!("/api/v1/network/traffic/stream?{query}")
    }
}

/// Parses one named SSE frame from a session or global egress traffic stream.
pub fn parse_egress_frame(
    event: &str,
    data: &str,
) -> Result<Option<EgressStreamItem>, serde_json::Error> {
    match event {
        "egress_traffic" | "traffic" => serde_json::from_str::<EgressTrafficEvent>(data)
            .map(|ev| EgressStreamItem::Traffic(Box::new(ev)))
            .map(Some),
        "resync" => Ok(Some(EgressStreamItem::Resync)),
        "revoked" => Ok(Some(EgressStreamItem::Revoked)),
        _ => Ok(None),
    }
}
