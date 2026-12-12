use super::admission_dispatch::start_configured_session;
use gatehouse_trace_context::{Operation, Unit};
use gatehouse_wire::{SessionAgentToolOverride, StartSessionEnvelope};
use mochiba_providers::ProviderBindings as _;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord, Versioned};
use mochiba_workspaces::WorkspaceBindings as _;
use std::future::Future;

pub trait SessionAdmission {
    fn start_session(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn start_with_credentials(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn start_with_credentials_override(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
        agent_tools_override: Option<SessionAgentToolOverride>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn start_configured(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
        provider: Option<mochiba_providers::SessionProvider>,
        workspace: Option<mochiba_workspaces::WorkspaceStart>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    #[allow(clippy::too_many_arguments)]
    fn start_configured_with_override(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
        provider: Option<mochiba_providers::SessionProvider>,
        workspace: Option<mochiba_workspaces::WorkspaceStart>,
        agent_tools_override: Option<SessionAgentToolOverride>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn session(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Versioned<SessionRecord>, ServerError>> + Send;
}

impl SessionAdmission for Gatehouse {
    async fn start_session(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
    ) -> Result<(), ServerError> {
        self.start_with_credentials(actor, machine_id, envelope, Vec::new())
            .await
    }
    async fn start_with_credentials(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
    ) -> Result<(), ServerError> {
        self.start_with_credentials_override(actor, machine_id, envelope, credentials, None)
            .await
    }
    async fn start_with_credentials_override(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
        agent_tools_override: Option<SessionAgentToolOverride>,
    ) -> Result<(), ServerError> {
        if envelope.request.options.provider_endpoint.is_some()
            || envelope.request.options.provider_bedrock.is_some()
            || envelope.request.options.provider_id.is_some()
        {
            return Err(ServerError::Forbidden);
        }
        self.ensure_unbound_credentials(actor, &credentials).await?;
        self.start_configured_with_override(
            actor,
            machine_id,
            envelope,
            credentials,
            None,
            None,
            agent_tools_override,
        )
        .await
    }
    async fn start_configured(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
        provider: Option<mochiba_providers::SessionProvider>,
        workspace: Option<mochiba_workspaces::WorkspaceStart>,
    ) -> Result<(), ServerError> {
        self.start_configured_with_override(
            actor,
            machine_id,
            envelope,
            credentials,
            provider,
            workspace,
            None,
        )
        .await
    }
    #[allow(clippy::too_many_arguments)]
    async fn start_configured_with_override(
        &self,
        actor: &Principal,
        machine_id: &str,
        envelope: StartSessionEnvelope,
        credentials: Vec<gatehouse_vault::LeaseRequest>,
        provider: Option<mochiba_providers::SessionProvider>,
        workspace: Option<mochiba_workspaces::WorkspaceStart>,
        agent_tools_override: Option<SessionAgentToolOverride>,
    ) -> Result<(), ServerError> {
        let session_id = envelope.request.session_id.to_string();
        Unit::new(Operation::SessionCreate)
            .with_session(&session_id)
            .run_result(start_configured_session(
                self,
                actor,
                machine_id,
                envelope,
                credentials,
                provider,
                workspace,
                agent_tools_override,
            ))
            .await
    }
    async fn session(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Versioned<SessionRecord>, ServerError> {
        let (doc, session): (_, SessionRecord) = self.document("sessions", id).await?;
        if session.owner_id != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        self.ensure_session_workspace_access(actor, &session)
            .await?;
        gatehouse_trace_context::note_session(id);
        Ok(Versioned {
            revision: doc.revision,
            value: session,
        })
    }
}
