use crate::{ApiError, Client};
pub use gatehouse_goal::*;
use gatehouse_wire::SessionId;
impl Client {
    pub async fn thread_goal(&self, id: SessionId) -> Result<Option<ThreadGoal>, ApiError> {
        self.get(&format!("/api/v1/sessions/{id}/goal")).await
    }
    pub async fn start_goal(
        &self,
        id: SessionId,
        request: &StartGoal,
    ) -> Result<ThreadGoal, ApiError> {
        self.put(&format!("/api/v1/sessions/{id}/goal"), request)
            .await
    }
    pub async fn control_goal(
        &self,
        id: SessionId,
        request: &GoalControl,
    ) -> Result<ThreadGoal, ApiError> {
        self.post(&format!("/api/v1/sessions/{id}/goal/control"), request)
            .await
    }
}
