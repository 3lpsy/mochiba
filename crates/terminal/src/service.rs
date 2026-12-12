use crate::access::{
    TerminalLiveness, ensure_terminal_runtime_access, list_terminals_inner, terminal_output_inner,
    terminal_read_access, terminal_state_signal, touch_terminal_inner,
};
use gatehouse_wire::{
    EnsureValid, RequestId, RuntimeCapability, TerminalOperation, TerminalRequest,
};
use mochiba_state::{
    Gatehouse, Machine, Principal, ServerError,
    service::now,
    terminal::{Buffer, Pending, close},
};
use std::{
    future::Future,
    time::{Duration, Instant},
};
use terminal_history::TerminalPage;

pub trait TerminalService {
    fn terminal_command(
        &self,
        actor: &Principal,
        request: TerminalRequest,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn terminal_output(
        &self,
        actor: &Principal,
        session_id: &str,
        terminal_id: RequestId,
        after: u64,
    ) -> impl Future<Output = Result<TerminalPage, ServerError>> + Send;
    fn touch_terminal(
        &self,
        actor: &Principal,
        session_id: &str,
        terminal_id: RequestId,
    ) -> impl Future<Output = Result<TerminalLiveness, ServerError>> + Send;
    fn list_terminals(
        &self,
        actor: &Principal,
        session: &str,
    ) -> impl Future<Output = Result<Vec<gatehouse_wire::RequestId>, ServerError>> + Send;
}

impl TerminalService for Gatehouse {
    #[allow(clippy::too_many_lines)]
    async fn terminal_command(
        &self,
        actor: &Principal,
        request: TerminalRequest,
    ) -> Result<(), ServerError> {
        request.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if actor.actor_id != request.actor_id {
            return Err(ServerError::Forbidden);
        }
        let session = terminal_read_access(self, actor, &request.session_id.to_string()).await?;
        let early_closed = {
            let mut hub = self.terminals.lock().await;
            if let Some(buffer) = hub.buffers.get_mut(&request.terminal_id) {
                if buffer.owner != actor.actor_id || buffer.session_id != session.id {
                    return Err(ServerError::Forbidden);
                }
                let prev_running = buffer.is_interactive();
                let prev_closed = buffer.is_closed;
                buffer.closed_operation(&request.operation).map(|result| {
                    let signal = (buffer.is_interactive() != prev_running
                        || buffer.is_closed != prev_closed)
                        .then(|| terminal_state_signal(buffer));
                    (result, signal)
                })
            } else {
                None
            }
        };
        if let Some((result, signal)) = early_closed {
            if let Some(signal) = signal {
                self.streams.publish_terminal(request.terminal_id, signal);
            }
            return result;
        }
        ensure_terminal_runtime_access(self, actor, &session).await?;
        let (_, machine): (_, Machine) = self.document("machines", &session.machine_id).await?;
        if machine.is_revoked || machine.is_draining || machine.expires_at <= now() {
            return Err(ServerError::Unavailable);
        }
        if matches!(request.operation, TerminalOperation::Open { .. })
            && !machine.capabilities.contains(&RuntimeCapability::Pty)
        {
            return Err(ServerError::Unsupported);
        }
        let connection = machine.connection_id.ok_or(ServerError::Unavailable)?;
        let (sender, receive) = {
            let mut hub = self.terminals.lock().await;
            let (_, sender) = hub
                .connections
                .get(&machine.id)
                .filter(|(current, _)| *current == connection)
                .ok_or(ServerError::Unavailable)?;
            let sender = sender.clone();
            if !hub.buffers.contains_key(&request.terminal_id) {
                if matches!(request.operation, TerminalOperation::Close) {
                    return Ok(());
                }
                if !matches!(request.operation, TerminalOperation::Open { .. }) {
                    return Err(ServerError::NotFound);
                }
                hub.ensure_room(request.session_id)?;
                hub.buffers.insert(
                    request.terminal_id,
                    Buffer::new(&request, machine.id.clone(), connection),
                );
            }
            let buffer = hub
                .buffers
                .get_mut(&request.terminal_id)
                .ok_or(ServerError::Unavailable)?;
            if buffer.owner != actor.actor_id
                || buffer.session_id != request.session_id
                || buffer.machine != machine.id
                || buffer.connection != connection
            {
                return Err(ServerError::Forbidden);
            }
            let prev_running = buffer.is_interactive();
            let prev_closed = buffer.is_closed;
            if let Some(result) = buffer.closed_operation(&request.operation) {
                let signal = (buffer.is_interactive() != prev_running
                    || buffer.is_closed != prev_closed)
                    .then(|| terminal_state_signal(buffer));
                drop(hub);
                if let Some(signal) = signal {
                    self.streams.publish_terminal(request.terminal_id, signal);
                }
                return result;
            }
            if buffer.pending.contains_key(&request.request_id) || buffer.pending.len() >= 16 {
                return Err(ServerError::Conflict);
            }
            let (ack, receive) = tokio::sync::oneshot::channel();
            buffer.pending.insert(
                request.request_id,
                Pending {
                    ack,
                    is_close: matches!(request.operation, TerminalOperation::Close),
                },
            );
            buffer.last_poll = Instant::now();
            (sender, receive)
        };
        let result = if sender
            .try_send(orch_control::ServerMessage::Terminal(request.clone()))
            .is_ok()
        {
            tokio::time::timeout(Duration::from_secs(8), receive)
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or(false)
        } else {
            false
        };
        let (post_result, signal) = {
            let mut hub = self.terminals.lock().await;
            let mut outcome = None;
            let mut signal = None;
            if let Some(buffer) = hub.buffers.get_mut(&request.terminal_id) {
                buffer.pending.remove(&request.request_id);
                if !result {
                    let prev_running = buffer.is_interactive();
                    let prev_closed = buffer.is_closed;
                    if let Some(closed_res) = buffer.closed_operation(&request.operation) {
                        outcome = Some(closed_res);
                    } else {
                        close(buffer);
                    }
                    if buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed {
                        signal = Some(terminal_state_signal(buffer));
                    }
                }
            }
            (outcome, signal)
        };
        if let Some(signal) = signal {
            self.streams.publish_terminal(request.terminal_id, signal);
        }
        if let Some(closed_res) = post_result {
            return closed_res;
        }
        result.then_some(()).ok_or(ServerError::Unavailable)
    }

    async fn terminal_output(
        &self,
        actor: &Principal,
        session_id: &str,
        terminal_id: RequestId,
        after: u64,
    ) -> Result<TerminalPage, ServerError> {
        terminal_output_inner(self, actor, session_id, terminal_id, after).await
    }

    async fn touch_terminal(
        &self,
        actor: &Principal,
        session_id: &str,
        terminal_id: RequestId,
    ) -> Result<TerminalLiveness, ServerError> {
        touch_terminal_inner(self, actor, session_id, terminal_id).await
    }

    async fn list_terminals(
        &self,
        actor: &Principal,
        session: &str,
    ) -> Result<Vec<gatehouse_wire::RequestId>, ServerError> {
        list_terminals_inner(self, actor, session).await
    }
}
