use std::future::Future;

use gatehouse_store::Change;
use gatehouse_wire::{
    AgentToolPolicy, EnsureValid, SessionAgentToolOverride, SessionAgentToolsView, SessionId,
};
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, SessionRecord, service::change};

use crate::lineage::AgentToolLineage as _;

pub(crate) const OVERRIDE_KIND: &str = "agent_tool_session_overrides";

pub trait AgentToolPolicyService {
    fn session_agent_tool_override(
        &self,
        session_id: SessionId,
    ) -> impl Future<Output = Result<Option<SessionAgentToolOverride>, ServerError>> + Send;

    fn effective_agent_tool_policy(
        &self,
        session_id: SessionId,
    ) -> impl Future<
        Output = Result<(Profile, Option<SessionAgentToolOverride>, AgentToolPolicy), ServerError>,
    > + Send;

    fn put_session_agent_tool_override(
        &self,
        actor: &Principal,
        session_id: SessionId,
        patch: SessionAgentToolOverride,
    ) -> impl Future<Output = Result<AgentToolPolicy, ServerError>> + Send;

    fn prepare_initial_override_change(
        &self,
        session_id: SessionId,
        profile: &Profile,
        patch: &SessionAgentToolOverride,
    ) -> Result<Change, ServerError>;

    fn session_agent_tools_view(
        &self,
        actor: &Principal,
        session_id: SessionId,
    ) -> impl Future<Output = Result<SessionAgentToolsView, ServerError>> + Send;
}

impl AgentToolPolicyService for Gatehouse {
    async fn session_agent_tool_override(
        &self,
        session_id: SessionId,
    ) -> Result<Option<SessionAgentToolOverride>, ServerError> {
        let Some(doc) = self
            .store
            .get(OVERRIDE_KIND, &session_id.to_string())
            .await?
        else {
            return Ok(None);
        };
        let value: SessionAgentToolOverride =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        Ok(Some(value))
    }

    async fn effective_agent_tool_policy(
        &self,
        session_id: SessionId,
    ) -> Result<(Profile, Option<SessionAgentToolOverride>, AgentToolPolicy), ServerError> {
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &session.start.request.profile_id.to_string())
            .await?;
        let session_override = self.session_agent_tool_override(session_id).await?;
        let effective = match &session_override {
            Some(patch) => profile.agent_tools.intersect(patch),
            None => profile.agent_tools.clone(),
        };
        Ok((profile, session_override, effective))
    }

    async fn put_session_agent_tool_override(
        &self,
        actor: &Principal,
        session_id: SessionId,
        patch: SessionAgentToolOverride,
    ) -> Result<AgentToolPolicy, ServerError> {
        session_id
            .ensure_valid()
            .map_err(|_| ServerError::Invalid)?;
        patch.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let _guard = self.mutation.lock().await;
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        ensure_owner_or_admin(actor, &session)?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &session.start.request.profile_id.to_string())
            .await?;
        if !patch.is_narrowing(&profile.agent_tools) {
            return Err(ServerError::Forbidden);
        }
        let existing = self
            .store
            .get(OVERRIDE_KIND, &session_id.to_string())
            .await?;
        if patch == SessionAgentToolOverride::default() {
            if let Some(doc) = existing {
                self.store
                    .apply(vec![Change {
                        kind: OVERRIDE_KIND.into(),
                        id: session_id.to_string(),
                        expected_revision: Some(doc.revision),
                        value: None,
                    }])
                    .await?;
            }
            return Ok(profile.agent_tools);
        }
        self.save(
            OVERRIDE_KIND,
            &session_id.to_string(),
            existing.map(|doc| doc.revision),
            &patch,
        )
        .await?;
        Ok(profile.agent_tools.intersect(&patch))
    }

    fn prepare_initial_override_change(
        &self,
        session_id: SessionId,
        profile: &Profile,
        patch: &SessionAgentToolOverride,
    ) -> Result<Change, ServerError> {
        patch.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if !patch.is_narrowing(&profile.agent_tools) {
            return Err(ServerError::Forbidden);
        }
        change(OVERRIDE_KIND, &session_id.to_string(), None, patch)
    }

    async fn session_agent_tools_view(
        &self,
        actor: &Principal,
        session_id: SessionId,
    ) -> Result<SessionAgentToolsView, ServerError> {
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        ensure_owner_or_admin(actor, &session)?;
        let (profile, session_override, effective_policy) =
            self.effective_agent_tool_policy(session_id).await?;
        let lineage = self.session_lineage(session_id).await?;
        let active_children = self.count_active_children(session_id).await?;
        Ok(SessionAgentToolsView {
            session_id,
            profile_policy: profile.agent_tools,
            session_override,
            effective_policy,
            lineage,
            active_children,
        })
    }
}

pub(crate) fn ensure_owner_or_admin(
    actor: &Principal,
    session: &SessionRecord,
) -> Result<(), ServerError> {
    if actor.is_admin || session.owner_id == actor.actor_id {
        Ok(())
    } else {
        Err(ServerError::Forbidden)
    }
}
