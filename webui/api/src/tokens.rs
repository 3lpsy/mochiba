use crate::{ApiError, Client, Principal};
use serde::Deserialize;
#[derive(Clone, PartialEq, Deserialize)]
pub struct ApiToken {
    pub id: String,
    pub principal: Principal,
    /// Absent for a seeded service token, which never expires.
    pub expires_at: Option<u64>,
    pub revoked: bool,
    #[serde(default)]
    pub is_service: bool,
    #[serde(default)]
    pub label: Option<String>,
}
#[derive(Clone, Deserialize)]
pub struct ApiTokenPage {
    pub server_time: u64,
    pub items: Vec<ApiToken>,
    pub next: Option<String>,
}
#[derive(Deserialize)]
pub struct IssuedApiToken {
    pub id: String,
    pub token: String,
}
impl Client {
    pub async fn api_tokens(&self, after: Option<&str>) -> Result<ApiTokenPage, ApiError> {
        let url = after.map_or_else(
            || Ok::<_, ApiError>("/api/v1/tokens?limit=50".to_owned()),
            |id| {
                Ok(format!(
                    "/api/v1/tokens?limit=50&after={}",
                    crate::request::segment(id)?
                ))
            },
        )?;
        self.get(&url).await
    }
    pub async fn issue_api_token(
        &self,
        principal: Principal,
        expires_at: u64,
    ) -> Result<IssuedApiToken, ApiError> {
        self.post(
            "/api/v1/tokens",
            &serde_json::json!({"principal":principal,"expires_at":expires_at}),
        )
        .await
    }
    pub async fn revoke_api_token(&self, id: &str) -> Result<serde_json::Value, ApiError> {
        self.delete(&format!("/api/v1/tokens/{}", crate::request::segment(id)?))
            .await
    }
}
