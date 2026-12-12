use gatehouse_wire::{
    NetworkAccess, NetworkPolicyDefinition, RuntimeCapability, SessionAction, SessionId,
};
use mochiba_accounts::ApiTokens as _;
use mochiba_state::{
    Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord, preview::PreviewLease,
    service::now,
};
use mochiba_workspaces::WorkspaceBindings as _;
use std::future::Future;

pub type PinnedPolicy = Option<(String, u64)>;

pub enum PreviewAvailability {
    Available(Box<SessionRecord>, Box<Machine>),
    Unavailable(String),
}

pub trait PreviewAccess: Sized {
    fn ensure_preview_access(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> impl Future<Output = Result<(SessionRecord, Machine, PinnedPolicy), ServerError>> + Send;
    fn preview_availability(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> impl Future<Output = Result<PreviewAvailability, ServerError>> + Send;
    fn ensure_preview_lease(
        &self,
        lease: &PreviewLease,
    ) -> impl Future<Output = Result<Machine, ServerError>> + Send;
}

impl PreviewAccess for Gatehouse {
    async fn ensure_preview_access(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> Result<(SessionRecord, Machine, PinnedPolicy), ServerError> {
        let (session, pinned_policy) = authorize_session_caller(self, actor, id).await?;
        if !is_active_status(&session.status) {
            return Err(ServerError::Conflict);
        }
        let (_, machine): (_, Machine) = self.document("machines", &session.machine_id).await?;
        if machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
            || machine.connection_id.is_none()
            || !machine
                .capabilities
                .contains(&RuntimeCapability::ServiceTunnels)
        {
            return Err(ServerError::Unavailable);
        }
        Ok((session, machine, pinned_policy))
    }

    async fn preview_availability(
        &self,
        actor: &Principal,
        id: SessionId,
    ) -> Result<PreviewAvailability, ServerError> {
        let (session, _pinned_policy) = authorize_session_caller(self, actor, id).await?;
        if self.preview_origin().is_none() {
            return Ok(PreviewAvailability::Unavailable(
                "Preview origin is not configured on this server.".into(),
            ));
        }
        if !is_active_status(&session.status) {
            return Ok(PreviewAvailability::Unavailable(
                "Session is not currently running.".into(),
            ));
        }
        let (_, machine): (_, Machine) = self.document("machines", &session.machine_id).await?;
        if machine.is_revoked
            || machine.is_draining
            || machine.expires_at <= now()
            || machine.connection_id.is_none()
        {
            return Ok(PreviewAvailability::Unavailable(
                "Session runtime worker is not connected.".into(),
            ));
        }
        if !machine
            .capabilities
            .contains(&RuntimeCapability::ServiceTunnels)
        {
            return Ok(PreviewAvailability::Unavailable(
                "Session runtime does not advertise ServiceTunnels.".into(),
            ));
        }
        Ok(PreviewAvailability::Available(
            Box::new(session),
            Box::new(machine),
        ))
    }

    async fn ensure_preview_lease(&self, lease: &PreviewLease) -> Result<Machine, ServerError> {
        if lease.expires <= now() {
            return Err(ServerError::Unauthenticated);
        }
        let actor = self.authenticate(lease.parent.expose_secret()).await?;
        let (_, machine, policy) = self.ensure_preview_access(&actor, lease.session).await?;
        if actor.actor_id != lease.actor
            || machine.connection_id != Some(lease.connection)
            || machine.id != lease.machine
            || policy != lease.policy
        {
            return Err(ServerError::Forbidden);
        }
        Ok(machine)
    }
}

async fn authorize_session_caller(
    server: &Gatehouse,
    actor: &Principal,
    id: SessionId,
) -> Result<(SessionRecord, PinnedPolicy), ServerError> {
    let (_, session): (_, SessionRecord) = server.document("sessions", &id.to_string()).await?;
    let (_, profile): (_, Profile) = server
        .document("profiles", &session.start.request.profile_id.to_string())
        .await?;
    let actions = [SessionAction::Observe, SessionAction::Terminal];
    if session.owner_id != actor.actor_id
        || session.revocation_pending
        || !actor.is_profile_allowed(profile.id)
        || !actor.is_target_allowed(&session.start.request.execution)
        || !profile.enabled
        || profile.runtime.network != session.start.request.options.runtime.network
        || !actions.into_iter().all(|action| {
            profile.allowed_actions.contains(&action)
                && session.start.request.allowed_actions.contains(&action)
        })
    {
        return Err(ServerError::Forbidden);
    }
    let pinned_policy = match &profile.runtime.network {
        NetworkAccess::Policy {
            id: policy_id,
            revision,
        } => {
            ensure_pinned_policy(server, policy_id, *revision).await?;
            Some((policy_id.clone(), *revision))
        }
        _ => None,
    };
    server
        .ensure_session_workspace_runtime_access(actor, &session)
        .await?;
    Ok((session, pinned_policy))
}

async fn ensure_pinned_policy(
    server: &Gatehouse,
    id: &str,
    revision: u64,
) -> Result<(), ServerError> {
    mochiba_state::service::ensure_name(id)?;
    let (document, value): (_, NetworkPolicyDefinition) =
        server.document("network_policies", id).await?;
    if revision == 0 || document.revision != revision || !value.enabled {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

fn is_active_status(status: &str) -> bool {
    matches!(
        status,
        "running" | "starting" | "ready" | "waiting_for_approval"
    )
}
