use super::state::SessionManager;
use crate::CoreError;
use gatehouse_wire::{ActorId, EnsureValid, SessionId};

impl SessionManager {
    /// Retained observations remain readable by their owner after runtime removal.
    pub async fn usage_records(
        &self,
        actor: ActorId,
        session: SessionId,
    ) -> Result<Vec<orch_usage::UsageRecord>, CoreError> {
        actor.ensure_valid()?;
        session.ensure_valid()?;
        Ok(self.usage.lock().await.records(actor, session)?)
    }

    /// Record Gatehouse event acknowledgements and compact delivered usage observations.
    pub async fn acknowledge_usage(
        &self,
        acknowledged: &[(SessionId, u64)],
    ) -> Result<usize, CoreError> {
        for &(session_id, _) in acknowledged {
            session_id.ensure_valid()?;
        }
        Ok(self
            .usage
            .lock()
            .await
            .acknowledge_and_compact(acknowledged)?)
    }
}
