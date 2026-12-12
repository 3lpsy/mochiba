use crate::{
    ApiError, Client, CredentialRecord, PutCredential, Revision, Team, TeamRecord, UseGrant,
    request::segment, wire,
};

impl Client {
    pub async fn secret_sources(
        &self,
    ) -> Result<std::collections::BTreeMap<String, String>, ApiError> {
        self.get("/api/v1/secret-sources").await
    }
    pub async fn credentials(&self) -> Result<Vec<CredentialRecord>, ApiError> {
        self.get("/api/v1/credentials").await
    }
    pub async fn put_credential(
        &self,
        request: &PutCredential,
    ) -> Result<CredentialRecord, ApiError> {
        self.put(
            &format!("/api/v1/credentials/{}", segment(&request.metadata.id)?),
            request,
        )
        .await
    }
    pub async fn grant(
        &self,
        id: &str,
        request: &Revision<UseGrant>,
    ) -> Result<CredentialRecord, ApiError> {
        self.post(
            &format!("/api/v1/credentials/{}/grants", segment(id)?),
            request,
        )
        .await
    }
    pub async fn credential_active(
        &self,
        id: &str,
        request: &Revision<bool>,
    ) -> Result<CredentialRecord, ApiError> {
        self.post(
            &format!("/api/v1/credentials/{}/active", segment(id)?),
            request,
        )
        .await
    }
    pub async fn teams(&self) -> Result<Vec<TeamRecord>, ApiError> {
        self.get("/api/v1/teams").await
    }
    pub async fn create_team(&self, team: &Team) -> Result<TeamRecord, ApiError> {
        self.post("/api/v1/teams", team).await
    }
    pub async fn team_members(
        &self,
        id: &str,
        request: &Revision<std::collections::BTreeSet<wire::ActorId>>,
    ) -> Result<TeamRecord, ApiError> {
        self.put(&format!("/api/v1/teams/{}/members", segment(id)?), request)
            .await
    }
    pub async fn credential_audit(
        &self,
        before: Option<&str>,
        limit: Option<u64>,
        target_kind: Option<wire::CredentialAuditTargetKind>,
    ) -> Result<wire::CredentialAuditPage, ApiError> {
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        if let Some(before) = before {
            params.append_pair("before", before);
        }
        if let Some(limit) = limit {
            params.append_pair("limit", &limit.to_string());
        }
        if let Some(kind) = target_kind {
            let label = serde_json::to_value(kind)
                .ok()
                .and_then(|value| value.as_str().map(str::to_owned))
                .ok_or(ApiError::Invalid)?;
            params.append_pair("target_kind", &label);
        }
        let query = params.finish();
        let path = if query.is_empty() {
            "/api/v1/audit/credentials".to_owned()
        } else {
            format!("/api/v1/audit/credentials?{query}")
        };
        self.get(&path).await
    }
}
