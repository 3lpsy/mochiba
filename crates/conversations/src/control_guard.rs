use gatehouse_store::Change;
use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand, HarnessEvent, SessionId};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, ServerError, service::change};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize)]
struct PendingControl {
    command_id: CommandId,
    command: HarnessCommand,
}

pub trait ConversationControlGuard {
    fn effective_session_policy(
        &self,
        actor: &mochiba_state::Principal,
        session: SessionId,
    ) -> impl Future<Output = Result<gatehouse_wire::ApprovalPolicy, ServerError>> + Send;
    fn reserve_session_control(
        &self,
        envelope: &CommandEnvelope,
    ) -> impl Future<Output = Result<Option<Change>, ServerError>> + Send;
    fn reject_session_control(
        &self,
        assignment: &orch_control::ServerMessage,
        is_success: bool,
    ) -> impl Future<Output = Result<Option<Change>, ServerError>> + Send;
    fn confirm_session_control(
        &self,
        session: SessionId,
        event: &HarnessEvent,
    ) -> impl Future<Output = Result<Vec<Change>, ServerError>> + Send;
}

impl ConversationControlGuard for Gatehouse {
    async fn effective_session_policy(
        &self,
        actor: &mochiba_state::Principal,
        session: SessionId,
    ) -> Result<gatehouse_wire::ApprovalPolicy, ServerError> {
        let record = self.session(actor, &session.to_string()).await?.value;
        let (_, user): (_, serde_json::Value) =
            self.document("users", &actor.actor_id.to_string()).await?;
        let current: mochiba_state::Principal = serde_json::from_value(user["principal"].clone())
            .map_err(|_| ServerError::Forbidden)?;
        if user["enabled"] != true
            || current.actor_id != actor.actor_id
            || !current.is_profile_allowed(record.start.request.profile_id)
            || !current.is_target_allowed(&record.start.request.execution)
        {
            return Err(ServerError::Forbidden);
        }
        let policy = match self
            .store
            .get("session_approval_policies", &session.to_string())
            .await?
        {
            Some(row) => serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?,
            None => record.start.request.options.approval_policy,
        };
        let (_, profile): (_, mochiba_state::Profile) = self
            .document("profiles", &record.start.request.profile_id.to_string())
            .await?;
        if !profile.enabled
            || !actor.is_profile_allowed(profile.id)
            || !profile.approval_policies.contains(&policy)
            || !(record
                .start
                .request
                .options
                .allowed_approval_policies
                .contains(&policy)
                || record.start.request.options.approval_policy == policy)
        {
            return Err(ServerError::Forbidden);
        }
        Ok(policy)
    }
    async fn reserve_session_control(
        &self,
        envelope: &CommandEnvelope,
    ) -> Result<Option<Change>, ServerError> {
        if !matches!(
            envelope.command,
            HarnessCommand::SelectModel { .. }
                | HarnessCommand::SelectEffort { .. }
                | HarnessCommand::SetPlanMode { .. }
                | HarnessCommand::SetApprovalPolicy { .. }
        ) {
            return Ok(None);
        }
        if self
            .store
            .get("pending_session_controls", &envelope.session_id.to_string())
            .await?
            .is_some()
        {
            return Err(ServerError::Conflict);
        }
        Ok(Some(change(
            "pending_session_controls",
            &envelope.session_id.to_string(),
            None,
            &PendingControl {
                command_id: envelope.command_id,
                command: envelope.command.clone(),
            },
        )?))
    }
    async fn reject_session_control(
        &self,
        assignment: &orch_control::ServerMessage,
        is_success: bool,
    ) -> Result<Option<Change>, ServerError> {
        if is_success {
            return Ok(None);
        }
        let orch_control::ServerMessage::Command { envelope, .. } = assignment else {
            return Ok(None);
        };
        let Some(doc) = self
            .store
            .get("pending_session_controls", &envelope.session_id.to_string())
            .await?
        else {
            return Ok(None);
        };
        let pending: PendingControl =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        Ok((pending.command_id == envelope.command_id)
            .then(|| deletion(envelope.session_id, doc.revision)))
    }
    async fn confirm_session_control(
        &self,
        session: SessionId,
        event: &HarnessEvent,
    ) -> Result<Vec<Change>, ServerError> {
        let mut changes = Vec::new();
        if let HarnessEvent::PlanModeChanged { enabled } = event {
            let prior = self
                .store
                .get("session_plan_modes", &session.to_string())
                .await?;
            changes.push(change(
                "session_plan_modes",
                &session.to_string(),
                prior.map(|row| row.revision),
                enabled,
            )?);
        }
        if let HarnessEvent::ApprovalPolicyChanged { policy } = event {
            let prior = self
                .store
                .get("session_approval_policies", &session.to_string())
                .await?;
            changes.push(change(
                "session_approval_policies",
                &session.to_string(),
                prior.map(|row| row.revision),
                policy,
            )?);
        }
        let Some(doc) = self
            .store
            .get("pending_session_controls", &session.to_string())
            .await?
        else {
            return Ok(changes);
        };
        let pending: PendingControl =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        let is_confirmed = match (&pending.command, event) {
            (
                HarnessCommand::SelectModel { model: expected },
                HarnessEvent::ModelChanged { model },
            ) => expected == model,
            (
                HarnessCommand::SelectEffort { effort: expected },
                HarnessEvent::EffortChanged { effort },
            ) => expected == effort,
            (
                HarnessCommand::SetApprovalPolicy { policy: expected },
                HarnessEvent::ApprovalPolicyChanged { policy },
            ) => expected == policy,
            (
                HarnessCommand::SetPlanMode { enabled: expected },
                HarnessEvent::PlanModeChanged { enabled },
            ) => expected == enabled,
            (_, HarnessEvent::Error { code, .. }) => {
                matches!(code.as_str(), "model_rejected" | "controls_rejected")
            }
            _ => false,
        };
        if is_confirmed {
            changes.push(deletion(session, doc.revision));
        }
        Ok(changes)
    }
}

fn deletion(session: SessionId, revision: u64) -> Change {
    Change {
        kind: "pending_session_controls".into(),
        id: session.to_string(),
        expected_revision: Some(revision),
        value: None,
    }
}
