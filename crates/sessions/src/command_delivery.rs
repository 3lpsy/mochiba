use gatehouse_wire::{
    ApprovalDecision, CommandDelivery, CommandEnvelope, CommandId, EnsureValid as _, EventEnvelope,
    HarnessCommand, HarnessEvent, NetworkPromptOutcome, SessionId,
};
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError, SessionRecord, service::change,
    streams::SessionSignal,
};
use std::future::Future;

pub trait SessionCommandDelivery {
    fn command_delivery(
        &self,
        actor: &Principal,
        session_id: SessionId,
        command: CommandId,
    ) -> impl Future<Output = Result<CommandDelivery, ServerError>> + Send;

    /// Intercepts Tier 2 Gatehouse-hosted `RespondNetworkPrompt` commands without forwarding to workers.
    fn try_resolve_gatehouse_network_prompt(
        &self,
        actor: &Principal,
        envelope: &CommandEnvelope,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
}

impl SessionCommandDelivery for Gatehouse {
    async fn command_delivery(
        &self,
        actor: &Principal,
        session_id: SessionId,
        command: CommandId,
    ) -> Result<CommandDelivery, ServerError> {
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        if actor.actor_id != session.owner_id
            || !actor.is_profile_allowed(session.start.request.profile_id)
            || !actor.is_target_allowed(&session.start.request.execution)
        {
            return Err(ServerError::Forbidden);
        }
        if let Some(doc) = self
            .store
            .get("gatehouse_command_results", &command.to_string())
            .await?
        {
            let (owner, accepted): (SessionId, bool) =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if owner != session_id {
                return Err(ServerError::NotFound);
            }
            return Ok(if accepted {
                CommandDelivery::Accepted
            } else {
                CommandDelivery::Rejected {
                    message: "Gatehouse rejected the command.".into(),
                }
            });
        }
        let (_, (owner, machine, sequence)): (_, (SessionId, String, u64)) = self
            .document("command_assignments", &command.to_string())
            .await?;
        if owner != session_id || machine != session.machine_id {
            return Err(ServerError::NotFound);
        }
        let key = format!("{machine}-{sequence:020}");
        let Some(result) = self.store.get("assignment_results", &key).await? else {
            return Ok(CommandDelivery::Pending);
        };
        if result.value == true {
            return Ok(CommandDelivery::Accepted);
        }
        let message = match self.store.get("assignment_failures", &key).await? {
            Some(record) => serde_json::from_value::<orch_control::AssignmentFailure>(record.value)
                .map_err(|_| ServerError::Invalid)?
                .message(),
            None => "The runtime rejected the command.",
        };
        Ok(CommandDelivery::Rejected {
            message: message.into(),
        })
    }

    async fn try_resolve_gatehouse_network_prompt(
        &self,
        actor: &Principal,
        envelope: &CommandEnvelope,
    ) -> Result<bool, ServerError> {
        let HarnessCommand::RespondNetworkPrompt {
            request_id,
            decision,
        } = envelope.command
        else {
            return Ok(false);
        };
        if !self
            .egress_prompts
            .is_pending(envelope.session_id, request_id)
        {
            return Ok(false);
        }
        envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
        if actor.actor_id != envelope.actor_id {
            return Err(ServerError::Forbidden);
        }
        let _guard = self.mutation.lock().await;
        let key = envelope.session_id.to_string();
        let (doc, mut session): (_, SessionRecord) = self.document("sessions", &key).await?;
        if actor.actor_id != session.owner_id
            || !actor.is_profile_allowed(session.start.request.profile_id)
            || !actor.is_target_allowed(&session.start.request.execution)
        {
            return Err(ServerError::Forbidden);
        }
        if matches!(session.status.as_str(), "completed" | "failed" | "stopped") {
            return Err(ServerError::Conflict);
        }
        let action = envelope.command.action();
        let (_, profile): (_, Profile) = self
            .document("profiles", &session.start.request.profile_id.to_string())
            .await?;
        if !profile.enabled
            || !profile.allowed_actions.contains(&action)
            || !session.start.request.allowed_actions.contains(&action)
        {
            return Err(ServerError::Forbidden);
        }
        let outcome = match decision {
            ApprovalDecision::AllowOnce => NetworkPromptOutcome::AllowOnce,
            ApprovalDecision::AllowSession => NetworkPromptOutcome::AllowSession,
            ApprovalDecision::Deny => NetworkPromptOutcome::Deny,
        };
        let Some(meta) = self
            .egress_prompts
            .peek_pending(envelope.session_id, request_id)
        else {
            return Ok(false);
        };
        if session.last_worker_sequence.is_none() {
            session.last_worker_sequence = Some(session.last_sequence);
        }
        let sequence = session.last_sequence.saturating_add(1);
        session.last_sequence = sequence;
        session.pending_network_prompts.remove(&request_id);
        let event = EventEnvelope {
            session_id: envelope.session_id,
            sequence,
            emitted_at_unix_ms: mochiba_state::service::now_ms(),
            event: HarnessEvent::NetworkPromptResolved {
                request_id,
                turn_id: None,
                host: meta.host,
                port: meta.port,
                protocol: meta.protocol,
                decision: outcome,
            },
        };
        let event_key = format!("{}-{sequence:020}", envelope.session_id);
        self.store
            .apply(vec![
                change("sessions", &key, Some(doc.revision), &session)?,
                change("session_events", &event_key, None, &event)?,
                change(
                    "gatehouse_command_results",
                    &envelope.command_id.to_string(),
                    None,
                    &(envelope.session_id, true),
                )?,
            ])
            .await?;
        // Unblock waiting Tier 2 traffic only after durable persistence commits.
        let _ = self
            .egress_prompts
            .resolve_prompt(envelope.session_id, request_id, outcome);
        self.streams
            .publish_session(envelope.session_id, SessionSignal::Event(event));
        self.changed.notify_waiters();
        Ok(true)
    }
}
