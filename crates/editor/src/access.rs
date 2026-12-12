use gatehouse_wire::{SessionAction, SessionId};
use mochiba_accounts::ApiTokens as _;
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord, editor::Lease, service::now,
};
use mochiba_terminal::TerminalConnections as _;
use mochiba_workspaces::WorkspaceBindings as _;
use std::future::Future;

pub trait EditorAccess: Sized {
    fn ensure_editor_access(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> impl Future<Output = Result<(SessionRecord, Machine), ServerError>> + Send;
    fn ensure_unused_editor_stopped(&self, expired: &Lease) -> impl Future<Output = bool> + Send;
    fn ensure_editor_lease(
        &self,
        lease: &Lease,
    ) -> impl Future<Output = Result<Machine, ServerError>> + Send;
}

impl EditorAccess for Gatehouse {
    async fn ensure_editor_access(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> Result<(SessionRecord, Machine), ServerError> {
        let (_, session): (_, SessionRecord) = self.document("sessions", &id.to_string()).await?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &session.start.request.profile_id.to_string())
            .await?;
        let actions = [
            SessionAction::Terminal,
            SessionAction::BrowseFiles,
            SessionAction::WriteFiles,
        ];
        if session.owner_id != actor.actor_id
            || !actor.is_profile_allowed(profile.id)
            || !actor.is_target_allowed(&session.start.request.execution)
            || !profile.enabled
            || !actions.into_iter().all(|a| {
                profile.allowed_actions.contains(&a)
                    && session.start.request.allowed_actions.contains(&a)
            })
        {
            return Err(ServerError::Forbidden);
        }
        if !matches!(
            session.status.as_str(),
            "running" | "starting" | "ready" | "waiting_for_approval"
        ) {
            return Err(ServerError::Conflict);
        }
        let (_, machine): (_, Machine) = self.document("machines", &session.machine_id).await?;
        if machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
            || machine.connection_id.is_none()
        {
            return Err(ServerError::Unavailable);
        }
        self.ensure_session_workspace_runtime_access(actor, &session)
            .await?;
        Ok((session, machine))
    }
    async fn ensure_unused_editor_stopped(&self, expired: &Lease) -> bool {
        let hub = self.editors.lock().await;
        for lease in hub.leases.values().filter(|lease| {
            lease.session == expired.session
                && lease.machine == expired.machine
                && lease.connection == expired.connection
        }) {
            if self.ensure_editor_lease(lease).await.is_ok() {
                return true;
            }
        }
        if let Ok(sender) = self
            .editor_sender(&expired.machine, expired.connection)
            .await
        {
            return sender
                .try_send(orch_control::ServerMessage::Editor(
                    gatehouse_wire::EditorRequest {
                        stream_id: gatehouse_wire::RequestId::new(),
                        session_id: expired.session,
                        actor_id: expired.actor,
                        operation: gatehouse_wire::EditorOperation::Shutdown,
                    },
                ))
                .is_ok();
        }
        true
    }
    async fn ensure_editor_lease(&self, lease: &Lease) -> Result<Machine, ServerError> {
        if lease.expires <= now() {
            return Err(ServerError::Unauthenticated);
        }
        let actor = self.authenticate(lease.parent.expose_secret()).await?;
        let (_, machine) = self.ensure_editor_access(&actor, lease.session).await?;
        if actor.actor_id != lease.actor
            || machine.connection_id != Some(lease.connection)
            || machine.id != lease.machine
        {
            return Err(ServerError::Forbidden);
        }
        Ok(machine)
    }
}
