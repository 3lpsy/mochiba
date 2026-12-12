use crate::{
    ConversationLifecycle as _, ConversationRecords as _,
    rollback_target::prepare_rollback_destination,
};
use gatehouse_conversation::Conversation;
use gatehouse_wire::SessionId;
use mochiba_sessions::{SessionAdmission as _, SessionPreparation as _};
use mochiba_state::{Gatehouse, Principal, ServerError};
use std::future::Future;

pub trait ConversationRecovery {
    fn rollback_switch(
        &self,
        actor: &Principal,
        conversation: &Conversation,
    ) -> impl Future<Output = ()> + Send;
    fn recover_switch(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<Conversation, ServerError>> + Send;
}

impl ConversationRecovery for Gatehouse {
    async fn rollback_switch(&self, actor: &Principal, conversation: &Conversation) {
        let Some(transition) = &conversation.transition else {
            return;
        };
        let session_id = conversation.id.to_string();
        let rollback = async {
            switch_phase(self, conversation.id, transition.id, "rollback").await?;
            prepare_rollback_destination(self, actor, conversation, transition).await?;
            let sequence = self
                .dispatch_lifecycle(
                    &conversation.machine_id,
                    actor.actor_id,
                    transition.source,
                    false,
                )
                .await?;
            self.await_assignment(&conversation.machine_id, sequence)
                .await
        };
        let outcome = gatehouse_trace_context::Unit::new(
            gatehouse_trace_context::Operation::ConversationRollback,
        )
        .with_session(&session_id)
        .run_result(rollback)
        .await;
        if let Err(error) = &outcome {
            tracing::warn!(target: "gatehouse_server::conversations::recovery", conversation_id = %conversation.id, transition_id = %transition.id, reason = %error, "agent switch recovery could not confirm source runtime");
        }
        let _guard = self.mutation.lock().await;
        if let Ok((doc, mut current)) = self
            .document::<Conversation>("conversations", &conversation.id.to_string())
            .await
        {
            if current.transition.as_ref().map(|value| value.id) != Some(transition.id) {
                return;
            }
            current.last_switch_error = Some(transition.failure.clone().unwrap_or_else(|| {
                "The destination could not start. The original agent was preserved.".into()
            }));
            if outcome.is_ok() {
                current.transition = None;
            } else if let Some(transition) = &mut current.transition {
                transition.phase = "recovery_required".into();
                transition.failure = Some("Runtime state could not be confirmed. Agent input remains blocked to avoid concurrent work.".into());
            }
            let _ = self
                .save(
                    "conversations",
                    &conversation.id.to_string(),
                    Some(doc.revision),
                    &current,
                )
                .await;
        }
    }
    async fn recover_switch(
        &self,
        actor: &Principal,
        session: SessionId,
    ) -> Result<Conversation, ServerError> {
        let conversation = {
            let _guard = self.mutation.lock().await;
            let mut conversation = self.conversation(actor, session).await?;
            let transition = conversation
                .transition
                .as_mut()
                .ok_or(ServerError::Conflict)?;
            if transition.phase != "recovery_required" {
                return Err(ServerError::Conflict);
            }
            transition.phase = "recovering".into();
            transition.coordinator_id = self.instance_id;
            let (doc, _): (_, Conversation) = self
                .document("conversations", &conversation.id.to_string())
                .await?;
            self.save(
                "conversations",
                &conversation.id.to_string(),
                Some(doc.revision),
                &conversation,
            )
            .await?;
            conversation
        };
        let server = self.clone();
        let owner = actor.clone();
        let recovery = conversation.clone();
        tokio::spawn(gatehouse_trace_context::in_current_context(async move {
            server.rollback_switch(&owner, &recovery).await;
        }));
        Ok(conversation)
    }
}
pub(super) async fn switch_phase(
    server_state: &Gatehouse,
    conversation: SessionId,
    expected_transition: gatehouse_wire::RequestId,
    phase: &str,
) -> Result<(), ServerError> {
    let _guard = server_state.mutation.lock().await;
    let (doc, mut current): (_, Conversation) = server_state
        .document("conversations", &conversation.to_string())
        .await?;
    if current.transition.as_ref().map(|value| value.id) != Some(expected_transition) {
        return Err(ServerError::Conflict);
    }
    current
        .transition
        .as_mut()
        .ok_or(ServerError::Conflict)?
        .phase = phase.into();
    server_state
        .save(
            "conversations",
            &conversation.to_string(),
            Some(doc.revision),
            &current,
        )
        .await
}

pub(super) async fn fail_unstarted_child(
    server_state: &Gatehouse,
    actor: &Principal,
    session: SessionId,
) -> Result<(), ServerError> {
    let _guard = server_state.mutation.lock().await;
    let record = server_state.session(actor, &session.to_string()).await?;
    server_state
        .fail_prepared_session(&record.value, record.revision)
        .await
}
