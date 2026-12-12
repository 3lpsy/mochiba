use crate::{
    ConversationCheckpointsFork as _, ConversationCheckpointsRecords as _, ConversationIdle as _,
    ConversationRecords as _, checkpoints::head::publish_revert, end_access::ensure_end_access,
};
use gatehouse_conversation::{Conversation, RevertThread};
use gatehouse_store::Change;
use gatehouse_wire::{SessionAction, SessionId};
use mochiba_session_links::SessionLineage as _;
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionRecord,
    service::{digest, now},
};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize)]
struct RevertReservation {
    fingerprint: String,
    expires_at: u64,
}
pub trait ConversationCheckpointsRevert {
    fn revert_thread(
        &self,
        actor: &Principal,
        source: SessionId,
        sequence: u64,
        request: &RevertThread,
    ) -> impl Future<Output = Result<Conversation, ServerError>> + Send;
}

impl ConversationCheckpointsRevert for Gatehouse {
    async fn revert_thread(
        &self,
        actor: &Principal,
        source: SessionId,
        sequence: u64,
        request: &RevertThread,
    ) -> Result<Conversation, ServerError> {
        if request.replacement.is_review || request.replacement.target.is_some() {
            return Err(ServerError::Invalid);
        }
        let fingerprint = digest(
            &serde_json::to_vec(&(actor.actor_id, source, sequence, request))
                .map_err(|_| ServerError::Invalid)?,
        );
        let root = self.conversation(actor, source).await?.id;
        let id = root.to_string();
        let dest = request.replacement.destination;
        let reservation_revision = {
            let _guard = self.mutation.lock().await;
            let head = self.conversation(actor, root).await?;
            self.checkpoint_access(actor, root, SessionAction::Observe)
                .await?;
            let receipt = format!("{root}-{dest}");
            if let Some(row) = self.store.get("thread_revisions", &receipt).await? {
                return if row.value["fingerprint"] == fingerprint {
                    Ok(head)
                } else {
                    Err(ServerError::Conflict)
                };
            }
            if head.active_session_id != request.expected_active || head.transition.is_some() {
                return Err(ServerError::Conflict);
            }
            self.ensure_session_not_ending(root).await?;
            let current = ensure_end_access(self, actor, head.active_session_id).await?;
            ensure_revert_idle(self, actor, &current, request.expected_sequence).await?;
            for child in &head.children {
                ensure_end_access(self, actor, child.session_id).await?;
            }
            let prior = self.store.get("thread_revert_pending", &id).await?;
            if prior.as_ref().is_some_and(|row| {
                row.value["fingerprint"] != fingerprint
                    && row.value["expires_at"].as_u64().unwrap_or(u64::MAX) > now()
            }) {
                return Err(ServerError::Conflict);
            }
            self.save(
                "thread_revert_pending",
                &id,
                prior.map(|row| row.revision),
                &RevertReservation {
                    fingerprint: fingerprint.clone(),
                    expires_at: now() + 300,
                },
            )
            .await?;
            self.store
                .get("thread_revert_pending", &id)
                .await?
                .ok_or(ServerError::Unavailable)?
                .revision
        };
        let result = async {
            Box::pin(self.fork_checkpoint(actor, source, sequence, &request.replacement)).await?;
            publish_revert(
                self,
                actor,
                root,
                request,
                &fingerprint,
                reservation_revision,
            )
            .await
        }
        .await;
        if result.is_err() {
            let _guard = self.mutation.lock().await;
            if self
                .store
                .get("thread_revert_pending", &id)
                .await?
                .is_some_and(|row| row.revision == reservation_revision)
            {
                self.store
                    .apply(vec![remove(
                        "thread_revert_pending",
                        &id,
                        reservation_revision,
                    )])
                    .await?;
            }
        }
        result
    }
}
pub(super) async fn ensure_no_revert(
    server: &Gatehouse,
    session: SessionId,
) -> Result<(), ServerError> {
    let root = server.conversation_id(session).await?.unwrap_or(session);
    if let Some(row) = server
        .store
        .get("thread_revert_pending", &root.to_string())
        .await?
    {
        let op: RevertReservation =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        if op.expires_at > now() {
            return Err(ServerError::Conflict);
        }
    }
    Ok(())
}

pub(super) async fn ensure_revert_idle(
    server: &Gatehouse,
    actor: &Principal,
    current: &SessionRecord,
    expected: u64,
) -> Result<(), ServerError> {
    if current.last_sequence != expected {
        return Err(ServerError::Conflict);
    }
    let (_, machine): (_, mochiba_state::Machine) =
        server.document("machines", &current.machine_id).await?;
    if machine.connection_id.is_some()
        && !machine.is_revoked
        && !machine.is_draining
        && machine.expires_at > now()
        && machine.last_heartbeat.saturating_add(60) >= now()
        && !matches!(
            current.status.as_str(),
            "reconciliation_required" | "failed" | "completed" | "stopped" | "disconnected"
        )
    {
        if current.status != "ready" {
            return Err(ServerError::Conflict);
        }
        server.ensure_turns_settled(actor, current.id).await?;
    }
    Ok(())
}
pub(super) fn remove(kind: &str, id: &str, revision: u64) -> Change {
    Change {
        kind: kind.into(),
        id: id.into(),
        expected_revision: Some(revision),
        value: None,
    }
}
