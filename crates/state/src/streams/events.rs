use gatehouse_wire::{ActorId, CommandId, EventEnvelope, SessionId, UserMessage};
use terminal_history::TerminalChunk;

#[derive(Debug, Clone)]
pub enum SessionSignal {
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogSignal {
    Upsert { session_id: SessionId },
    Remove { session_id: SessionId },
    Refresh,
}

#[derive(Debug, Clone)]
pub enum TerminalSignal {
    Output(TerminalChunk),
    State {
        is_running: bool,
        is_closed: bool,
        next: u64,
        history_lost: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthRevocationEvent {
    TokenRevoked { token_digest: String },
    ActorRevoked { actor_id: ActorId },
    SessionRevoked { session_id: SessionId },
}
