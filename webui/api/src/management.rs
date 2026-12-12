use crate::{ApiError, Client, Profile, Revision};
use serde_json::Value;

impl Client {
    pub async fn update_team(
        &self,
        request: &Revision<crate::Team>,
    ) -> Result<crate::TeamRecord, ApiError> {
        self.put(
            &format!(
                "/api/v1/teams/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }
    pub async fn credential_grants(&self, id: &str) -> Result<Vec<crate::UseGrant>, ApiError> {
        self.get(&format!(
            "/api/v1/credentials/{}/grants",
            crate::request::segment(id)?
        ))
        .await
    }

    pub async fn put_profile(
        &self,
        request: &Revision<Profile>,
    ) -> Result<crate::Versioned<Profile>, ApiError> {
        self.put(&format!("/api/v1/profiles/{}", request.value.id), request)
            .await
    }
    pub async fn revoke_machine(&self, id: &str) -> Result<Value, ApiError> {
        self.post(
            &format!("/api/v1/machines/{}/revoke", crate::request::segment(id)?),
            &(),
        )
        .await
    }
}

impl Client {
    pub async fn update_credential_metadata(
        &self,
        request: &crate::Revision<crate::CredentialMetadata>,
    ) -> Result<crate::CredentialRecord, crate::ApiError> {
        self.put(
            &format!(
                "/api/v1/credentials/{}/metadata",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }
}
