use gatehouse_wire::{RequestId, SessionAction};
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord,
    service::now,
    streams::TerminalSignal,
    terminal::{Buffer, close},
};
use mochiba_workspaces::WorkspaceBindings as _;
use std::time::Instant;
use terminal_history::TerminalPage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalLiveness {
    pub is_running: bool,
    pub is_closed: bool,
    pub latest: u64,
    pub lost_through: u64,
}

pub(crate) fn terminal_state_signal(buffer: &Buffer) -> TerminalSignal {
    TerminalSignal::State {
        is_running: buffer.is_interactive(),
        is_closed: buffer.is_closed,
        next: buffer.history.latest(),
        history_lost: false,
    }
}

pub(crate) async fn touch_terminal_inner(
    server: &Gatehouse,
    actor: &Principal,
    session_id: &str,
    terminal_id: RequestId,
) -> Result<TerminalLiveness, ServerError> {
    let session = terminal_read_access(server, actor, session_id).await?;
    let (_, machine): (_, Machine) = server.document("machines", &session.machine_id).await?;
    let (liveness, state_signal) = {
        let mut hub = server.terminals.lock().await;
        let buffer = hub
            .buffers
            .get_mut(&terminal_id)
            .ok_or(ServerError::NotFound)?;
        if buffer.owner != actor.actor_id || buffer.session_id != session.id {
            return Err(ServerError::Forbidden);
        }
        let prev_running = buffer.is_interactive();
        let prev_closed = buffer.is_closed;
        if machine.connection_id != Some(buffer.connection)
            || machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
        {
            close(buffer);
        }
        buffer.last_poll = Instant::now();
        buffer.finish_drain();
        let liveness = TerminalLiveness {
            is_running: buffer.is_interactive(),
            is_closed: buffer.is_closed,
            latest: buffer.history.latest(),
            lost_through: buffer.history.lost_through(),
        };
        let signal = (liveness.is_running != prev_running || liveness.is_closed != prev_closed)
            .then(|| terminal_state_signal(buffer));
        (liveness, signal)
    };
    if let Some(signal) = state_signal {
        server.streams.publish_terminal(terminal_id, signal);
    }
    Ok(liveness)
}

pub(crate) async fn terminal_output_inner(
    server: &Gatehouse,
    actor: &Principal,
    session_id: &str,
    terminal_id: RequestId,
    after: u64,
) -> Result<TerminalPage, ServerError> {
    let session = terminal_read_access(server, actor, session_id).await?;
    let (_, machine): (_, Machine) = server.document("machines", &session.machine_id).await?;
    let (page, signal) = {
        let mut hub = server.terminals.lock().await;
        let buffer = hub
            .buffers
            .get_mut(&terminal_id)
            .ok_or(ServerError::NotFound)?;
        if buffer.owner != actor.actor_id || buffer.session_id != session.id {
            return Err(ServerError::Forbidden);
        }
        let prev_running = buffer.is_interactive();
        let prev_closed = buffer.is_closed;
        if machine.connection_id != Some(buffer.connection)
            || machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
        {
            close(buffer);
        }
        buffer.last_poll = Instant::now();
        buffer.finish_drain();
        let mut page = buffer
            .history
            .page(after, buffer.is_closed)
            .ok_or(ServerError::Invalid)?;
        page.is_running = buffer.is_interactive();
        let signal = (buffer.is_interactive() != prev_running || buffer.is_closed != prev_closed)
            .then(|| terminal_state_signal(buffer));
        (page, signal)
    };
    if let Some(signal) = signal {
        server.streams.publish_terminal(terminal_id, signal);
    }
    Ok(page)
}

pub(crate) async fn list_terminals_inner(
    server: &Gatehouse,
    actor: &Principal,
    session: &str,
) -> Result<Vec<RequestId>, ServerError> {
    let session = terminal_read_access(server, actor, session).await?;
    Ok(server
        .terminals
        .lock()
        .await
        .buffers
        .iter()
        .filter(|(_, b)| {
            b.session_id == session.id && b.owner == actor.actor_id && !b.is_dismissed()
        })
        .map(|(id, _)| *id)
        .collect())
}

pub(crate) async fn ensure_terminal_runtime_access(
    server: &Gatehouse,
    actor: &Principal,
    session: &SessionRecord,
) -> Result<(), ServerError> {
    if matches!(
        session.status.as_str(),
        "completed" | "failed" | "stopped" | "reconciliation_required"
    ) {
        return Err(ServerError::Conflict);
    }
    server
        .ensure_session_workspace_runtime_access(actor, session)
        .await
}

pub(crate) async fn terminal_read_access(
    server: &Gatehouse,
    actor: &Principal,
    id: &str,
) -> Result<SessionRecord, ServerError> {
    let (_, session): (_, SessionRecord) = server.document("sessions", id).await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &session.start.request.profile_id.to_string())
        .await?;
    if session.owner_id != actor.actor_id
        || !actor.is_target_allowed(&session.start.request.execution)
        || !actor.is_profile_allowed(profile.id)
        || !profile.enabled
        || !profile.allowed_actions.contains(&SessionAction::Terminal)
        || !session
            .start
            .request
            .allowed_actions
            .contains(&SessionAction::Terminal)
    {
        return Err(ServerError::Forbidden);
    }
    server
        .ensure_session_workspace_access(actor, &session)
        .await?;
    Ok(session)
}
