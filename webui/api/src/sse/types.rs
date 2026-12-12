use gatehouse_wire::{CommandId, EventEnvelope, RequestId, SessionId};
use serde::Deserialize;

use crate::{Document, SessionSummary, TerminalChunk, UserMessage};

/// Named SSE events emitted by `GET /api/v1/sessions/{id}/stream`.
pub const SESSION_STREAM_EVENTS: &[&str] = &[
    "session_event",
    "message",
    "message_status",
    "session_status",
    "resync",
    "revoked",
];

/// Named SSE events emitted by `GET /api/v1/sessions/stream`.
pub const CATALOG_STREAM_EVENTS: &[&str] =
    &["catalog_upsert", "catalog_remove", "resync", "revoked"];

/// Named SSE events emitted by `GET /api/v1/sessions/{session}/terminals/{terminal}/stream`.
pub const TERMINAL_STREAM_EVENTS: &[&str] =
    &["terminal_output", "terminal_state", "resync", "revoked"];

/// Raw frame delivered by [`crate::sse::EventSourceStream`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseFrame {
    Open,
    Event { name: String, data: String },
    Error,
}

/// Typed items emitted on a session transcript SSE stream.
#[derive(Debug, Clone, PartialEq)]
pub enum SessionStreamItem {
    Event(EventEnvelope),
    Message(UserMessage),
    MessageStatus {
        sequence: u64,
        command_id: CommandId,
        delivery_status: String,
        rejection_reason: Option<String>,
    },
    Status {
        status: String,
        failure_reason: Option<String>,
        last_sequence: u64,
        end_status: Option<String>,
    },
    Resync,
    Revoked,
}

/// Typed items emitted on the sidebar session catalog SSE stream.
#[derive(Debug, Clone, PartialEq)]
pub enum CatalogStreamItem {
    Upsert(Box<Document<SessionSummary>>),
    Remove { id: SessionId },
    Resync,
    Revoked,
}

/// Typed items emitted on a workspace terminal SSE stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalStreamItem {
    Output(TerminalChunk),
    State {
        is_running: bool,
        is_closed: bool,
        next: u64,
        history_lost: bool,
    },
    Resync,
    Revoked,
}

#[derive(Deserialize)]
struct MessageStatusPayload {
    sequence: u64,
    command_id: CommandId,
    delivery_status: String,
    #[serde(default)]
    rejection_reason: Option<String>,
}

#[derive(Deserialize)]
struct SessionStatusPayload {
    status: String,
    #[serde(default)]
    failure_reason: Option<String>,
    #[serde(default)]
    last_sequence: u64,
    #[serde(default)]
    end_status: Option<String>,
}

#[derive(Deserialize)]
struct CatalogRemovePayload {
    id: SessionId,
}

#[derive(Deserialize)]
struct TerminalStatePayload {
    is_running: bool,
    is_closed: bool,
    next: u64,
    #[serde(default)]
    history_lost: bool,
}

/// Builds the session transcript SSE URL with independent event and message cursors.
pub fn session_stream_url(id: SessionId, after_sequence: u64, after_message: u64) -> String {
    format!(
        "/api/v1/sessions/{id}/stream?after_sequence={after_sequence}&after_message={after_message}"
    )
}

/// Builds the session catalog SSE URL.
pub fn catalog_stream_url() -> String {
    "/api/v1/sessions/stream".to_owned()
}

/// Builds the terminal output SSE URL with the last received chunk sequence.
pub fn terminal_stream_url(session: SessionId, terminal: RequestId, after: u64) -> String {
    format!("/api/v1/sessions/{session}/terminals/{terminal}/stream?after={after}")
}

/// Parses one named SSE frame from the session transcript stream.
pub fn parse_session_frame(
    event: &str,
    data: &str,
) -> Result<Option<SessionStreamItem>, serde_json::Error> {
    match event {
        "session_event" => serde_json::from_str::<EventEnvelope>(data)
            .map(SessionStreamItem::Event)
            .map(Some),
        "message" => serde_json::from_str::<UserMessage>(data)
            .map(SessionStreamItem::Message)
            .map(Some),
        "message_status" => {
            let payload: MessageStatusPayload = serde_json::from_str(data)?;
            Ok(Some(SessionStreamItem::MessageStatus {
                sequence: payload.sequence,
                command_id: payload.command_id,
                delivery_status: payload.delivery_status,
                rejection_reason: payload.rejection_reason,
            }))
        }
        "session_status" => {
            let payload: SessionStatusPayload = serde_json::from_str(data)?;
            Ok(Some(SessionStreamItem::Status {
                status: payload.status,
                failure_reason: payload.failure_reason,
                last_sequence: payload.last_sequence,
                end_status: payload.end_status,
            }))
        }
        "resync" => Ok(Some(SessionStreamItem::Resync)),
        "revoked" => Ok(Some(SessionStreamItem::Revoked)),
        _ => Ok(None),
    }
}

/// Parses one named SSE frame from the session catalog stream.
pub fn parse_catalog_frame(
    event: &str,
    data: &str,
) -> Result<Option<CatalogStreamItem>, serde_json::Error> {
    match event {
        "catalog_upsert" => serde_json::from_str::<Document<SessionSummary>>(data)
            .map(|doc| CatalogStreamItem::Upsert(Box::new(doc)))
            .map(Some),
        "catalog_remove" => {
            let payload: CatalogRemovePayload = serde_json::from_str(data)?;
            Ok(Some(CatalogStreamItem::Remove { id: payload.id }))
        }
        "resync" => Ok(Some(CatalogStreamItem::Resync)),
        "revoked" => Ok(Some(CatalogStreamItem::Revoked)),
        _ => Ok(None),
    }
}

/// Parses one named SSE frame from the workspace terminal stream.
pub fn parse_terminal_frame(
    event: &str,
    data: &str,
) -> Result<Option<TerminalStreamItem>, serde_json::Error> {
    match event {
        "terminal_output" => serde_json::from_str::<TerminalChunk>(data)
            .map(TerminalStreamItem::Output)
            .map(Some),
        "terminal_state" => {
            let payload: TerminalStatePayload = serde_json::from_str(data)?;
            Ok(Some(TerminalStreamItem::State {
                is_running: payload.is_running,
                is_closed: payload.is_closed,
                next: payload.next,
                history_lost: payload.history_lost,
            }))
        }
        "resync" => Ok(Some(TerminalStreamItem::Resync)),
        "revoked" => Ok(Some(TerminalStreamItem::Revoked)),
        _ => Ok(None),
    }
}
