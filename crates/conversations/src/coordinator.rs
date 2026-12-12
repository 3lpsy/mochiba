use crate::{
    ConversationEndAccess as _, ConversationIdle as _, ConversationLifecycle as _,
    ConversationPreview as _, ConversationRecords as _, ConversationRecovery as _,
    activation::activate_child, archive::archive_conversation, idle::ensure_switch_idle,
    recovery::switch_phase, retained::ensure_retained_binding,
};
use gatehouse_conversation::{ConfirmSwitch, Conversation, SwitchPreview, SwitchTransition};
use gatehouse_wire::{RequestId, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_sessions::{SessionAdmission as _, SessionProviderLaunch as _};
use mochiba_state::{Gatehouse, Principal, ServerError, service::change};
use std::future::Future;

pub trait ConversationCoordinator {
    fn begin_switch(
        &self,
        actor: &Principal,
        session: SessionId,
        confirmation: ConfirmSwitch,
    ) -> impl Future<Output = Result<Conversation, ServerError>> + Send;
}

impl ConversationCoordinator for Gatehouse {
    async fn begin_switch(
        &self,
        actor: &Principal,
        session: SessionId,
        confirmation: ConfirmSwitch,
    ) -> Result<Conversation, ServerError> {
        let preview = self
            .preview_switch(actor, session, &confirmation.request)
            .await?;
        if preview.preview_id != confirmation.preview_id {
            return Err(ServerError::Conflict);
        }
        let conversation = {
            let _guard = self.mutation.lock().await;
            let root = self.conversation_id(session).await?.unwrap_or(session);
            let lifecycle_fence = self.conversation_lifecycle_fence(root).await?;
            let mut conversation = self.conversation(actor, session).await?;
            ensure_switch_idle(self, actor, &conversation).await?;
            if conversation.active_session_id != preview.active_session_id
                || conversation.history_cursor != preview.transfer.through_cursor
            {
                return Err(ServerError::Conflict);
            }
            if self
                .session(actor, &conversation.active_session_id.to_string())
                .await?
                .value
                .last_sequence
                != preview.source_event_sequence
            {
                return Err(ServerError::Conflict);
            }
            self.ensure_turns_settled(actor, conversation.active_session_id)
                .await?;
            let destination = preview.retained_session_id.unwrap_or_default();
            conversation.last_switch_error = None;
            conversation.transition = Some(SwitchTransition {
                coordinator_id: self.instance_id,
                id: RequestId::new(),
                source: conversation.active_session_id,
                destination,
                phase: "preparing".into(),
                failure: None,
            });
            let (doc, _): (_, Conversation) = self
                .document("conversations", &conversation.id.to_string())
                .await?;
            let mut changes = vec![change(
                "conversations",
                &conversation.id.to_string(),
                Some(doc.revision),
                &conversation,
            )?];
            changes.push(lifecycle_fence);
            if preview.retained_session_id.is_none() {
                changes.push(change(
                    "session_conversations",
                    &destination.to_string(),
                    None,
                    &conversation.id,
                )?);
                changes.push(change(
                    "continuation_parents",
                    &destination.to_string(),
                    None,
                    &conversation.active_session_id,
                )?);
            }
            self.store.apply(changes).await?;
            conversation
        };
        // The switch outlives the request but stays in its trace.
        tokio::spawn(gatehouse_trace_context::in_current_context(
            switch_detached(
                self.clone(),
                actor.clone(),
                conversation.clone(),
                confirmation,
                preview,
            ),
        ));
        Ok(conversation)
    }
}

/// One switch unit; a failed switch restores the source agent.
async fn switch_detached(
    server: Gatehouse,
    actor: Principal,
    mut conversation: Conversation,
    confirmation: ConfirmSwitch,
    preview: SwitchPreview,
) {
    let session_id = conversation.id.to_string();
    let result =
        gatehouse_trace_context::Unit::new(gatehouse_trace_context::Operation::ConversationSwitch)
            .with_session(&session_id)
            .run_result(run_switch(
                &server,
                &actor,
                &conversation,
                &confirmation,
                &preview,
            ))
            .await;
    let Err(error) = result else {
        return;
    };
    let phase = server
        .document::<Conversation>("conversations", &session_id)
        .await
        .ok()
        .and_then(|(_, value)| value.transition.map(|transition| transition.phase))
        .unwrap_or_else(|| "unknown".into());
    tracing::warn!(target: "gatehouse_server::conversations::coordinator", conversation_id = %conversation.id, phase, reason = %error, "agent switch failed; restoring source");
    if phase == "preparing"
        && let Some(transition) = &mut conversation.transition
    {
        transition.failure = Some("Conversation history could not be saved to the workspace. The original agent was preserved. Check orchestrator filesystem logs before retrying.".into());
    }
    server.rollback_switch(&actor, &conversation).await;
}

async fn run_switch(
    server_state: &Gatehouse,
    actor: &Principal,
    conversation: &Conversation,
    confirmation: &ConfirmSwitch,
    preview: &SwitchPreview,
) -> Result<(), ServerError> {
    let transition = conversation
        .transition
        .as_ref()
        .ok_or(ServerError::Conflict)?;
    archive_conversation(server_state, actor, conversation, preview).await?;
    switch_phase(
        server_state,
        conversation.id,
        transition.id,
        "suspending_source",
    )
    .await?;
    let sequence = server_state
        .dispatch_lifecycle(
            &conversation.machine_id,
            actor.actor_id,
            transition.source,
            true,
        )
        .await?;
    server_state
        .await_assignment(&conversation.machine_id, sequence)
        .await?;
    let (mut start, _) = server_state
        .switch_start(actor, conversation, &confirmation.request)
        .await?;
    if preview.retained_session_id.is_some() {
        ensure_retained_binding(
            server_state,
            actor,
            transition.destination,
            &confirmation.request,
        )
        .await?;
        switch_phase(
            server_state,
            conversation.id,
            transition.id,
            "resuming_target",
        )
        .await?;
        let sequence = server_state
            .dispatch_lifecycle(
                &conversation.machine_id,
                actor.actor_id,
                transition.destination,
                false,
            )
            .await?;
        server_state
            .await_assignment(&conversation.machine_id, sequence)
            .await?;
    } else {
        switch_phase(
            server_state,
            conversation.id,
            transition.id,
            "starting_target",
        )
        .await?;
        start.request.session_id = transition.destination;
        start.idempotency_key = gatehouse_wire::CommandId::new();
        server_state
            .start_with_provider(
                actor,
                &conversation.machine_id,
                start,
                confirmation
                    .request
                    .target
                    .account_id
                    .as_deref()
                    .ok_or(ServerError::Forbidden)?,
            )
            .await?;
        server_state
            .await_session_ready(transition.destination)
            .await?;
    }
    activate_child(server_state, actor, conversation, confirmation, preview).await
}
