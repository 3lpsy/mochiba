use crate::access::terminal_state_signal;
use gatehouse_wire::{
    RequestId, TerminalEnvelope, TerminalEvent, TerminalOperation, TerminalRequest,
};
use mochiba_guards::MachineAccess as _;
use mochiba_state::{Gatehouse, ServerError, streams::TerminalSignal, terminal::close};
use std::{collections::BTreeMap, future::Future};
use terminal_history::TerminalChunk;

use tokio::sync::mpsc;
const DETACH_SECONDS: u64 = 30 * 60;

pub trait TerminalConnections {
    fn editor_sender(
        &self,
        id: &str,
        connection: RequestId,
    ) -> impl Future<Output = Result<mpsc::Sender<orch_control::ServerMessage>, ServerError>> + Send;
    fn attach_terminals(
        &self,
        id: &str,
        connection: RequestId,
    ) -> impl Future<Output = mpsc::Receiver<orch_control::ServerMessage>> + Send;
    fn disconnect_terminals(
        &self,
        id: &str,
        connection: RequestId,
    ) -> impl Future<Output = ()> + Send;
    fn terminal_event(
        &self,
        id: &str,
        connection: RequestId,
        envelope: TerminalEnvelope,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn expire_terminals(&self, id: &str, connection: RequestId) -> impl Future<Output = ()> + Send;
}

impl TerminalConnections for Gatehouse {
    async fn editor_sender(
        &self,
        id: &str,
        connection: RequestId,
    ) -> Result<mpsc::Sender<orch_control::ServerMessage>, ServerError> {
        self.terminals
            .lock()
            .await
            .connections
            .get(id)
            .filter(|(current, _)| *current == connection)
            .map(|(_, sender)| sender.clone())
            .ok_or(ServerError::Unavailable)
    }
    async fn attach_terminals(
        &self,
        id: &str,
        connection: RequestId,
    ) -> mpsc::Receiver<orch_control::ServerMessage> {
        let (sender, receiver) = mpsc::channel(32);
        let closed = {
            let mut hub = self.terminals.lock().await;
            hub.connections.insert(id.into(), (connection, sender));
            let mut signals = Vec::new();
            for (terminal_id, buffer) in &mut hub.buffers {
                if buffer.machine == id && buffer.connection != connection {
                    let prev_running = buffer.is_interactive();
                    let prev_closed = buffer.is_closed;
                    close(buffer);
                    if buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed {
                        signals.push((*terminal_id, terminal_state_signal(buffer)));
                    }
                }
            }
            signals
        };
        for (terminal_id, signal) in closed {
            self.streams.publish_terminal(terminal_id, signal);
        }
        receiver
    }
    async fn disconnect_terminals(&self, id: &str, connection: RequestId) {
        let closed = {
            let mut hub = self.terminals.lock().await;
            if hub
                .connections
                .get(id)
                .is_some_and(|(current, _)| *current == connection)
            {
                hub.connections.remove(id);
            }
            let mut signals = Vec::new();
            for (terminal_id, buffer) in &mut hub.buffers {
                if buffer.machine == id && buffer.connection == connection {
                    let prev_running = buffer.is_interactive();
                    let prev_closed = buffer.is_closed;
                    close(buffer);
                    if buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed {
                        signals.push((*terminal_id, terminal_state_signal(buffer)));
                    }
                }
            }
            signals
        };
        for (terminal_id, signal) in closed {
            self.streams.publish_terminal(terminal_id, signal);
        }
    }
    async fn terminal_event(
        &self,
        id: &str,
        connection: RequestId,
        envelope: TerminalEnvelope,
    ) -> Result<(), ServerError> {
        let (_, machine): (_, mochiba_state::Machine) = self.document("machines", id).await?;
        self.ensure_connection(&machine, connection).await?;
        let terminal_id = envelope.terminal_id;
        let published = {
            let mut hub = self.terminals.lock().await;
            let Some(buffer) = hub.buffers.get_mut(&terminal_id) else {
                drop(hub);
                if matches!(
                    envelope.event,
                    TerminalEvent::Closed | TerminalEvent::Acknowledged { .. }
                ) {
                    let (_, session): (_, mochiba_state::SessionRecord) = self
                        .document("sessions", &envelope.session_id.to_string())
                        .await?;
                    if session.machine_id == id {
                        return Ok(());
                    }
                }
                return Err(ServerError::Forbidden);
            };
            if buffer.machine != id
                || buffer.connection != connection
                || buffer.session_id != envelope.session_id
            {
                return Err(ServerError::Forbidden);
            }
            match envelope.event {
                TerminalEvent::Acknowledged {
                    request_id,
                    is_success,
                } => {
                    let prev_running = buffer.is_interactive();
                    let prev_closed = buffer.is_closed;
                    if buffer.close_request == Some(request_id) {
                        buffer.close_confirmed = is_success;
                        buffer.close_sent = is_success;
                        buffer.close_request = None;
                    }
                    if let Some(pending) = buffer.pending.remove(&request_id) {
                        if pending.is_close && is_success {
                            // The PTY's output stream can still carry bytes queued before the close.
                            buffer.dismiss();
                            buffer.close_sent = true;
                            buffer.close_confirmed = true;
                        }
                        let _ = pending.ack.send(is_success);
                    }
                    (buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed)
                        .then(|| terminal_state_signal(buffer))
                }
                TerminalEvent::Closed => {
                    let prev_running = buffer.is_interactive();
                    let prev_closed = buffer.is_closed;
                    buffer.close_confirmed = true;
                    buffer.is_closed = true;
                    (buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed)
                        .then(|| terminal_state_signal(buffer))
                }
                TerminalEvent::Output { sequence, bytes } => {
                    if buffer.is_closed {
                        return Ok(());
                    }
                    let chunk = TerminalChunk {
                        sequence,
                        bytes: bytes.clone(),
                    };
                    if !buffer.history.append(sequence, bytes) {
                        return Err(ServerError::Conflict);
                    }
                    hub.trim_history();
                    Some(TerminalSignal::Output(chunk))
                }
            }
        };
        if let Some(signal) = published {
            self.streams.publish_terminal(terminal_id, signal);
        }
        Ok(())
    }
    async fn expire_terminals(&self, id: &str, connection: RequestId) {
        let signals = {
            let mut hub = self.terminals.lock().await;
            let sender = hub
                .connections
                .get(id)
                .filter(|(current, _)| *current == connection)
                .map(|(_, sender)| sender.clone());
            let mut signals = Vec::new();
            for (terminal_id, buffer) in &mut hub.buffers {
                let prev_running = buffer.is_interactive();
                let prev_closed = buffer.is_closed;
                buffer.finish_drain();
                if buffer.machine == id
                    && buffer.connection == connection
                    && !buffer.close_sent
                    && (buffer.last_poll.elapsed().as_secs() > DETACH_SECONDS || buffer.is_closed)
                {
                    close(buffer);
                    let request_id = RequestId::new();
                    let command = orch_control::ServerMessage::Terminal(TerminalRequest {
                        request_id,
                        terminal_id: *terminal_id,
                        actor_id: buffer.owner,
                        session_id: buffer.session_id,
                        operation: TerminalOperation::Close,
                    });
                    buffer.close_sent = sender
                        .as_ref()
                        .is_some_and(|sender| sender.try_send(command).is_ok());
                    if buffer.close_sent {
                        buffer.close_request = Some(request_id);
                    }
                }
                if buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed {
                    signals.push((*terminal_id, terminal_state_signal(buffer)));
                }
            }
            let connections: BTreeMap<_, _> = hub
                .connections
                .iter()
                .map(|(id, (connection, _))| (id.clone(), *connection))
                .collect();
            hub.buffers.retain(|_, buffer| {
                buffer.last_poll.elapsed().as_secs() < DETACH_SECONDS
                    || !buffer.is_reclaimable(connections.get(&buffer.machine).copied())
            });
            signals
        };
        for (terminal_id, signal) in signals {
            self.streams.publish_terminal(terminal_id, signal);
        }
    }
}
