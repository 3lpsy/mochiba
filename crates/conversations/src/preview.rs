use crate::{
    ConversationControlGuard as _, ConversationHistory as _, ConversationIdle as _,
    ConversationRecords as _, history::snapshot_history, idle::ensure_switch_idle,
    retained::ensure_retained_binding,
};
use gatehouse_conversation::{
    AgentTarget, Conversation, SwitchPreview, SwitchRequest, plan_transfer,
};
use gatehouse_wire::{EnsureValid, SessionId, StartSessionEnvelope};
use mochiba_providers::ProviderLaunch as _;
use mochiba_sessions::SessionSecrets as _;
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError, SessionRecord,
    service::{change, digest},
};
use std::future::Future;

pub trait ConversationPreview {
    fn preview_switch(
        &self,
        actor: &Principal,
        session: SessionId,
        request: &SwitchRequest,
    ) -> impl Future<Output = Result<SwitchPreview, ServerError>> + Send;
    fn switch_start(
        &self,
        actor: &Principal,
        conversation: &Conversation,
        request: &SwitchRequest,
    ) -> impl Future<Output = Result<(StartSessionEnvelope, AgentTarget), ServerError>> + Send;
}

impl ConversationPreview for Gatehouse {
    async fn preview_switch(
        &self,
        actor: &Principal,
        session: SessionId,
        request: &SwitchRequest,
    ) -> Result<SwitchPreview, ServerError> {
        let _guard = self.mutation.lock().await;
        let mut conversation = self.conversation(actor, session).await?;
        ensure_switch_idle(self, actor, &conversation).await?;
        let (start, target) = self.switch_start(actor, &conversation, request).await?;
        let id = conversation.id.to_string();
        if self.store.get("conversations", &id).await?.is_none() {
            self.store
                .apply(vec![
                    change("conversations", &id, None, &conversation)?,
                    change(
                        "session_conversations",
                        &session.to_string(),
                        None,
                        &conversation.id,
                    )?,
                ])
                .await?;
        }
        snapshot_history(self, actor, &mut conversation).await?;
        self.ensure_turns_settled(actor, conversation.active_session_id)
            .await?;
        let retained = conversation
            .children
            .iter()
            .find(|child| child.target == target);
        if retained.is_none() && conversation.children.len() >= 16 {
            return Err(ServerError::Conflict);
        }
        if retained.is_some_and(|child| child.session_id == conversation.active_session_id) {
            return Err(ServerError::Conflict);
        }
        if let Some(child) = retained {
            ensure_retained_binding(self, actor, child.session_id, request).await?;
        }
        let archive = format!(
            ".gatehouse-history-{}-{}.jsonl",
            conversation.id, conversation.history_cursor
        );
        let transfer = plan_transfer(
            &self.canonical_history(&conversation).await?,
            retained.map_or(0, |child| child.acknowledged_cursor),
            &request.transfer,
            &archive,
        )
        .map_err(|_| ServerError::Invalid)?;
        let active_approval_policy = self
            .effective_session_policy(actor, conversation.active_session_id)
            .await?;
        let effective_approval_policy = match retained {
            Some(child) => {
                self.effective_session_policy(actor, child.session_id)
                    .await?
            }
            None => start.request.options.approval_policy,
        };
        let fingerprint = digest(
            &serde_json::to_vec(&(
                request,
                &target,
                &start,
                conversation.history_cursor,
                conversation.active_session_id,
                retained.map(|child| child.session_id),
                active_approval_policy,
                effective_approval_policy,
            ))
            .map_err(|_| ServerError::Invalid)?,
        );
        Ok(SwitchPreview {
            active_approval_policy, effective_approval_policy,
            source_event_sequence: conversation.children.iter().find(|child| child.session_id == conversation.active_session_id).ok_or(ServerError::Unavailable)?.last_event_sequence, preview_id: fingerprint, conversation_id: conversation.id,
            active_session_id: conversation.active_session_id, retained_session_id: retained.map(|child| child.session_id),
            target, transfer, cost_notice: "A different account or model may charge uncached input. Retained native history can also be billed again. Transfer size is an estimate; pricing and cache availability are unknown until reported by the provider.".into() })
    }
    async fn switch_start(
        &self,
        actor: &Principal,
        conversation: &Conversation,
        request: &SwitchRequest,
    ) -> Result<(StartSessionEnvelope, AgentTarget), ServerError> {
        let (_, source): (_, SessionRecord) = self
            .document("sessions", &conversation.active_session_id.to_string())
            .await?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &conversation.profile_id.to_string())
            .await?;
        let mut start = source.start;
        start.request.options.approval_policy = self
            .effective_session_policy(actor, conversation.active_session_id)
            .await?;
        start.request.harness = request.target.harness;
        if let Some(mode) = self
            .store
            .get(
                "session_plan_modes",
                &conversation.active_session_id.to_string(),
            )
            .await?
        {
            start.request.options.is_plan_requested =
                serde_json::from_value(mode.value).map_err(|_| ServerError::Unavailable)?;
        }
        start.request.options.model = request.target.model.clone();
        start.request.options.acp_agent_id = request.target.acp_agent_id.clone();
        start.request.options.provider_id = None;
        start.request.options.provider_endpoint = None;
        start.request.options.provider_bedrock = None;
        start.request.assets = profile.assets.clone();
        start.request.options.allowed_approval_policies = start
            .request
            .options
            .allowed_approval_policies
            .intersection(&profile.approval_policies)
            .copied()
            .collect();
        start.ensure_valid().map_err(|_| ServerError::Invalid)?;
        let shared_path = self
            .store
            .get(
                "session_workspaces",
                &conversation.active_session_id.to_string(),
            )
            .await?
            .and_then(|row| {
                serde_json::from_value::<gatehouse_wire::WorkspaceBinding>(row.value).ok()
            })
            .filter(|binding| binding.storage_id.is_some())
            .map(|binding| binding.path);
        mochiba_sessions::ensure_profile_with_shared_workspace(
            &profile,
            &start,
            shared_path.as_deref(),
        )?;
        let profile_secrets = self
            .profile_secret_requests(
                actor,
                &profile,
                start.request.harness,
                start.request.session_id,
            )
            .await?;
        for secret in profile_secrets {
            self.vault()?
                .get_usable(
                    gatehouse_vault::Access {
                        actor_id: actor.actor_id,
                        is_admin: actor.is_admin,
                    },
                    &secret.credential_id,
                )
                .await?;
        }
        if request.target.harness == gatehouse_wire::HarnessKind::Acp {
            ensure_acp_switch_target(self, conversation, &request.target).await?;
        } else if let Some(account) = &request.target.account_id {
            mochiba_state::service::ensure_name(account)?;
            start = self.resolve_provider_start(actor, start, account).await?.0;
        } else if !conversation
            .children
            .iter()
            .any(|child| child.target == request.target)
        {
            return Err(ServerError::Forbidden);
        }
        let target = AgentTarget {
            model: start.request.options.model.clone(),
            ..request.target.clone()
        };
        Ok((start, target))
    }
}

async fn ensure_acp_switch_target(
    server: &Gatehouse,
    conversation: &Conversation,
    target: &AgentTarget,
) -> Result<(), ServerError> {
    if target.account_id.is_some() {
        return Err(ServerError::Invalid);
    }
    let (_, machine): (_, mochiba_state::Machine) = server
        .document("machines", &conversation.machine_id)
        .await?;
    let Some(agent_id) = target.acp_agent_id.as_deref() else {
        return Err(ServerError::Invalid);
    };
    if !machine.acp_agents.iter().any(|agent| agent.id == agent_id) {
        return Err(ServerError::Unavailable);
    }
    Ok(())
}
