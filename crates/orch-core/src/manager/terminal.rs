use std::collections::BTreeMap;
use std::sync::Arc;

use gatehouse_wire::{
    EnsureValid, ExecutionTarget, NetworkAccess, RuntimeCapability, TerminalOperation,
    TerminalRequest,
};
use orch_runtime::{
    BackendKind, ExecutionBackend as _, PtySession, PtySpec, RuntimeError, RuntimeProcessId,
};

use super::SessionManager;
pub(crate) use super::terminal_types::{ManagedTerminal, TerminalContext};
use crate::{CoreError, receipt::ReceiptFingerprint};

impl SessionManager {
    #[allow(clippy::too_many_lines)]
    pub async fn terminal(
        &self,
        request: TerminalRequest,
    ) -> Result<Option<Arc<dyn PtySession>>, CoreError> {
        request.ensure_valid()?;
        let session = self.running_session(request.session_id).await?;
        self.policy
            .ensure_terminal_authorized(request.actor_id, &session)?;
        if session.is_stopping() {
            return Err(CoreError::SessionUnavailable);
        }
        let fingerprint = ReceiptFingerprint::encode(&request)?;
        let mut terminals = session.terminals.lock().await;
        if session.is_stopping() {
            return Err(CoreError::SessionUnavailable);
        }
        if let Some(terminal) = terminals.get(&request.terminal_id)
            && let Some(previous) = terminal.receipts.get(&request.request_id)
        {
            return if previous == &fingerprint {
                Ok(None)
            } else {
                Err(CoreError::Conflict("terminal request changed"))
            };
        }
        if let TerminalOperation::Open { columns, rows } = request.operation {
            if terminals.contains_key(&request.terminal_id)
                || terminals.len() >= gatehouse_wire::TERMINALS_PER_SESSION
            {
                return Err(CoreError::CapacityExhausted);
            }
            // Local/Firemage host shells cannot enforce NetworkAccess::Policy or Disabled policies.
            if matches!(
                session.terminal_context.execution,
                ExecutionTarget::Local { .. } | ExecutionTarget::Firemage
            ) && session.terminal_context.runtime.network != NetworkAccess::Unrestricted
            {
                return Err(CoreError::Unauthorized(
                    "terminal is unsupported for this runtime policy",
                ));
            }
            if !session
                .supervised_backend
                .capabilities()
                .contains(&RuntimeCapability::Pty)
            {
                return Err(orch_driver::DriverError::from(RuntimeError::Unsupported(
                    "runtime PTY execution",
                ))
                .into());
            }
            let process_id = match session.supervised_backend.latest_process_id().await {
                Some(id) => id,
                None if matches!(
                    session.supervised_backend.kind(),
                    BackendKind::Local | BackendKind::Firemage
                ) =>
                {
                    RuntimeProcessId::parse(format!("session:{}", session.session_id()))
                        .map_err(orch_driver::DriverError::from)?
                }
                None => return Err(CoreError::SessionUnavailable),
            };
            let (identity, working_directory, home_directory) =
                session.terminal_context.pty_target(&session.home);
            let terminal = session
                .supervised_backend
                .spawn_pty(PtySpec {
                    process_id,
                    working_directory,
                    home_directory,
                    identity,
                    columns,
                    rows,
                    command: None,
                })
                .await
                .map_err(orch_driver::DriverError::from)?;
            terminals.insert(
                request.terminal_id,
                ManagedTerminal {
                    process: Arc::clone(&terminal),
                    receipts: BTreeMap::from([(request.request_id, fingerprint)]),
                },
            );
            return Ok(Some(terminal));
        }
        if matches!(request.operation, TerminalOperation::Close) {
            if let Some(terminal) = terminals.get(&request.terminal_id) {
                terminal
                    .process
                    .close()
                    .await
                    .map_err(orch_driver::DriverError::from)?;
                terminals.remove(&request.terminal_id);
            }
            return Ok(None);
        }
        let terminal = terminals
            .get_mut(&request.terminal_id)
            .ok_or(CoreError::SessionUnavailable)?;
        if terminal.receipts.len() >= 16_384 {
            return Err(CoreError::CapacityExhausted);
        }
        // Record consumption before writing bytes. Failed or partial input must not be replayed.
        terminal.receipts.insert(request.request_id, fingerprint);
        match request.operation {
            TerminalOperation::Input { bytes } => tokio::time::timeout(
                std::time::Duration::from_secs(5),
                terminal.process.write(&bytes),
            )
            .await
            .map_err(|_| CoreError::SessionUnavailable)?
            .map_err(orch_driver::DriverError::from)?,
            TerminalOperation::Resize { columns, rows } => {
                terminal
                    .process
                    .resize(columns, rows)
                    .await
                    .map_err(orch_driver::DriverError::from)?;
            }
            _ => return Err(CoreError::SessionUnavailable),
        }
        Ok(None)
    }

    pub async fn close_terminals(&self) -> Result<(), CoreError> {
        let sessions: Vec<_> = self
            .state
            .lock()
            .await
            .sessions
            .values()
            .filter_map(|slot| match slot {
                super::state::SessionSlot::Running(session) => Some(session.clone()),
                super::state::SessionSlot::Starting { .. } => None,
            })
            .collect();
        let mut failure = None;
        for session in sessions {
            if let Err(error) = Self::close_session_terminals(&session).await {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    pub(super) async fn close_session_terminals(
        session: &crate::session::ManagedSession,
    ) -> Result<(), CoreError> {
        let mut failure = None;
        {
            let mut editor = session.editor.lock().await;
            if let Some(process) = editor.as_mut() {
                match process.close().await {
                    Ok(()) => {
                        editor.take();
                    }
                    Err(error) => failure = Some(CoreError::io("close editor", error)),
                }
            }
        }
        let mut terminals = session.terminals.lock().await;
        let ids: Vec<_> = terminals.keys().copied().collect();
        for id in ids {
            let terminal = &terminals[&id];
            match terminal.process.close().await {
                Ok(()) => {
                    terminals.remove(&id);
                }
                Err(error) => {
                    failure.get_or_insert(orch_driver::DriverError::from(error).into());
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests;
