use crate::{ApiError, Client};
use gatehouse_wire::{FollowupDelivery, FollowupRequest, QueuedFollowup, SessionId};

impl Client {
    pub async fn followups(&self, session: SessionId) -> Result<Vec<QueuedFollowup>, ApiError> {
        self.get(&format!("/api/v1/sessions/{session}/followups"))
            .await
    }

    pub async fn enqueue_followup(
        &self,
        session: SessionId,
        request: &FollowupRequest,
    ) -> Result<QueuedFollowup, ApiError> {
        self.post(&format!("/api/v1/sessions/{session}/followups"), request)
            .await
    }

    pub async fn cancel_followup(
        &self,
        session: SessionId,
        item: &QueuedFollowup,
    ) -> Result<bool, ApiError> {
        let is_dispatched = matches!(
            item.delivery,
            FollowupDelivery::Dispatched { .. } | FollowupDelivery::Rejected
        );
        self.delete(&format!(
            "/api/v1/sessions/{session}/followups/{}?expected={}&is_dispatched={is_dispatched}",
            item.request.id, item.command_id
        ))
        .await
    }
}
