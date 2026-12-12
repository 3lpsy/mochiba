use crate::ServerError;
use gatehouse_wire::{ActorId, RequestId, SessionId, TerminalOperation, TerminalRequest};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};
use tokio::sync::oneshot;

pub struct Buffer {
    pub session_id: SessionId,
    pub owner: ActorId,
    pub machine: String,
    pub connection: RequestId,
    pub history: terminal_history::History,
    pub is_closed: bool,
    dismissed_at: Option<Instant>,
    pub close_sent: bool,
    pub close_request: Option<RequestId>,
    pub close_confirmed: bool,
    pub last_poll: Instant,
    pub pending: BTreeMap<RequestId, Pending>,
}
pub struct Pending {
    pub ack: oneshot::Sender<bool>,
    pub is_close: bool,
}
impl Buffer {
    pub fn is_interactive(&self) -> bool {
        !self.is_closed && !self.is_dismissed()
    }
    pub fn is_dismissed(&self) -> bool {
        self.dismissed_at.is_some()
    }
    pub fn dismiss(&mut self) {
        self.dismissed_at.get_or_insert_with(Instant::now);
    }
    pub fn finish_drain(&mut self) {
        // A surviving child can hold the slave PTY open after the shell exits.
        if self.close_confirmed
            && self
                .dismissed_at
                .is_some_and(|at| at.elapsed() >= Duration::from_secs(30))
        {
            self.is_closed = true;
        }
    }
    pub fn closed_operation(
        &mut self,
        operation: &TerminalOperation,
    ) -> Option<Result<(), ServerError>> {
        if self.is_interactive() {
            return None;
        }
        Some(match operation {
            TerminalOperation::Close => {
                self.dismiss();
                Ok(())
            }
            TerminalOperation::Resize { .. } => Ok(()),
            _ => Err(ServerError::Conflict),
        })
    }
    pub fn is_reclaimable(&self, connection: Option<RequestId>) -> bool {
        self.is_closed
            && self.pending.is_empty()
            && (connection != Some(self.connection)
                || (self.close_confirmed && self.close_sent && self.close_request.is_none()))
    }
    pub fn new(request: &TerminalRequest, machine: String, connection: RequestId) -> Self {
        Self {
            session_id: request.session_id,
            owner: request.actor_id,
            machine,
            connection,
            history: terminal_history::History::default(),
            is_closed: false,
            dismissed_at: None,
            close_sent: false,
            close_request: None,
            close_confirmed: false,
            last_poll: Instant::now(),
            pending: BTreeMap::new(),
        }
    }
}
pub fn close(buffer: &mut Buffer) {
    buffer.is_closed = true;
    for (_, sender) in std::mem::take(&mut buffer.pending) {
        let _ = sender.ack.send(false);
    }
}
