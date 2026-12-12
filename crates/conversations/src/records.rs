use gatehouse_conversation::{AgentTarget, Conversation, ConversationChild};
use gatehouse_wire::SessionId;
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::SessionAdmission as _;
use std::future::Future;

use mochiba_providers::SessionProvider;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};

pub trait ConversationRecords {
    fn conversation(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<Conversation, ServerError>> + Send;
}

impl ConversationRecords for Gatehouse {
    async fn conversation(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<Conversation, ServerError> {
        let record = self.session(actor, &session.to_string()).await?;
        if !actor.is_profile_allowed(record.value.start.request.profile_id)
            || !actor.is_target_allowed(&record.value.start.request.execution)
        {
            return Err(ServerError::Forbidden);
        }
        if let Some(id) = self.conversation_id(session).await? {
            let (_, mut value): (_, Conversation) =
                self.document("conversations", &id.to_string()).await?;
            if value.owner_id != actor.actor_id || !actor.is_profile_allowed(value.profile_id) {
                return Err(ServerError::Forbidden);
            }
            if let Some(transition) = &mut value.transition
                && transition.coordinator_id != self.instance_id
            {
                transition.phase = "recovery_required".into();
                transition.failure = Some("Server restarted during the switch. Recover the original agent before sending another prompt.".into());
            }
            return Ok(value);
        }
        let record = record.value;
        Ok(Conversation {
            id: session,
            owner_id: actor.actor_id,
            profile_id: record.start.request.profile_id,
            machine_id: record.machine_id.clone(),
            workspace: record.start.request.workspace.clone(),
            active_session_id: session,
            children: vec![ConversationChild {
                session_id: session,
                target: session_target(self, &record).await?,
                acknowledged_cursor: 0,
                last_event_sequence: 0,
                last_message_sequence: 0,
            }],
            history_cursor: 0,
            history_scope: None,
            transition: None,
            last_switch_error: None,
        })
    }
}
pub(crate) async fn session_target(
    server: &Gatehouse,
    session: &SessionRecord,
) -> Result<AgentTarget, ServerError> {
    let binding = server
        .store
        .get("session_providers", &session.id.to_string())
        .await?
        .map(|row| serde_json::from_value::<SessionProvider>(row.value))
        .transpose()
        .map_err(|_| ServerError::Unavailable)?;
    Ok(AgentTarget {
        harness: session.start.request.harness,
        acp_agent_id: session.start.request.options.acp_agent_id.clone(),
        account_id: binding.map(|binding| binding.account_id),
        model: session.start.request.options.model.clone(),
    })
}
