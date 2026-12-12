use crate::{ApiError, Client};
use gatehouse_wire::ProfileId;
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct DuplicateProfile {
    pub name: String,
    pub expected_revision: u64,
}
impl Client {
    pub async fn duplicate_profile(
        &self,
        id: &ProfileId,
        request: &DuplicateProfile,
    ) -> Result<ProfileId, ApiError> {
        self.post(&format!("/api/v1/profiles/{id}/duplicate"), request)
            .await
    }
}
