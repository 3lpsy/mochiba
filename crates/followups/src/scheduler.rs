use crate::{FollowupQueue as _, queue::ensure_followup_access};
use gatehouse_store::{Change, Document};
use gatehouse_wire::{CommandEnvelope, CommandId, HarnessCommand, TurnId};
use mochiba_accounts::User;
use mochiba_conversations::ConversationIdle as _;
use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::SessionCommandDelivery as _;
use mochiba_state::{
    Gatehouse, ServerError, SessionRecord,
    service::{change, now},
};
use std::{future::Future, time::Duration};

pub trait FollowupScheduler {
    fn run_followups(
        &self,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn dispatch_followup(
        &self,
        doc: Document,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl FollowupScheduler for Gatehouse {
    async fn run_followups(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), ServerError> {
        let mut after = None;
        loop {
            match self
                .store
                .list_page("followups", after.as_deref(), 32)
                .await
            {
                Ok(page) => {
                    for row in page.documents {
                        if *shutdown.borrow() {
                            return Ok(());
                        }
                        // Offline workers, busy turns and revoked grants leave the item available to its owner.
                        match self.dispatch_followup(row).await {
                            Ok(())
                            | Err(
                                ServerError::Conflict
                                | ServerError::Forbidden
                                | ServerError::NotFound,
                            ) => {}
                            Err(e) => {
                                tracing::debug!(target: "gatehouse_server::followups::scheduler", error=%e,"follow-up remains queued");
                            }
                        }
                    }
                    after = page.next;
                }
                Err(e) => {
                    tracing::warn!(target: "gatehouse_server::followups::scheduler", error=%e,"follow-up queue unavailable");
                    after = None;
                }
            }
            if after.is_none() {
                tokio::select! {_=shutdown.changed()=>return Ok(()),()=tokio::time::sleep(Duration::from_secs(2))=>{}}
            }
        }
    }
    async fn dispatch_followup(&self, doc: Document) -> Result<(), ServerError> {
        use gatehouse_wire::{CommandDelivery, FollowupDelivery};
        let mut entry: super::queue::Entry =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if entry.item.next_at > now() || entry.item.delivery == FollowupDelivery::Rejected {
            return Ok(());
        }
        // Only a due item is a unit of work; the rest is a scan.
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::FollowupDispatch,
            async move {
                let item = &mut entry.item;
                let _guard = self.mutation.lock().await;
                if self
                    .store
                    .get("followups", &doc.id)
                    .await?
                    .is_none_or(|latest| latest.revision != doc.revision)
                {
                    return Ok(());
                }
                let (_, user): (_, User) = self
                    .document("users", &entry.grant.actor_id.to_string())
                    .await?;
                if !user.enabled {
                    return Err(ServerError::Forbidden);
                }
                if let FollowupDelivery::Dispatched { target, .. } = item.delivery {
                    match self
                        .command_delivery(&user.principal, target, item.command_id)
                        .await?
                    {
                        CommandDelivery::Pending => return Ok(()),
                        CommandDelivery::Rejected { .. } => {
                            item.delivery = FollowupDelivery::Rejected;
                        }
                        CommandDelivery::Accepted => {
                            if let Some(interval) = item.request.repeat_seconds {
                                let step = u64::from(interval);
                                item.next_at +=
                                    ((now().saturating_sub(item.next_at) / step) + 1) * step;
                                item.command_id = CommandId::new();
                                item.turn_id = TurnId::new();
                                item.delivery = FollowupDelivery::Queued;
                            } else {
                                self.store
                                    .apply(vec![Change {
                                        kind: "followups".into(),
                                        id: doc.id,
                                        expected_revision: Some(doc.revision),
                                        value: None,
                                    }])
                                    .await?;
                                return Ok(());
                            }
                        }
                    }
                    self.save("followups", &doc.id, Some(doc.revision), &entry)
                        .await?;
                    return Ok(());
                }
                let conversation = self.followup_thread(&user.principal, item.session).await?;
                if conversation.transition.is_some() {
                    return Err(ServerError::Conflict);
                }
                let target = conversation.active_session_id;
                // A later move must satisfy both the submitting credential's scope and today's account grants.
                ensure_followup_access(self, &entry.grant, target).await?;
                ensure_followup_access(self, &user.principal, target).await?;
                let (_, session): (_, SessionRecord) =
                    self.document("sessions", &target.to_string()).await?;
                let (_, machine): (_, mochiba_state::Machine) =
                    self.document("machines", &session.machine_id).await?;
                if machine.connection_id.is_none()
                    || machine.last_heartbeat.saturating_add(60) < now()
                {
                    return Ok(());
                }
                self.ensure_turns_settled(&user.principal, target).await?;
                let command = CommandEnvelope {
                    actor_id: user.principal.actor_id,
                    session_id: target,
                    command_id: item.command_id,
                    command: HarnessCommand::SendMessage {
                        turn_id: item.turn_id,
                        text: item.request.text.clone(),
                    },
                };
                item.delivery = FollowupDelivery::Dispatched {
                    target,
                    sent_at: now(),
                };
                let next = change("followups", &doc.id, Some(doc.revision), &entry)?;
                self.dispatch_command(&user.principal, command, vec![next])
                    .await
            },
        )
        .await
    }
}
