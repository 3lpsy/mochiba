use crate::{ApiError, AuthResult, AuthState, BrowserConfig, Client};
use gatehouse_wire::{
    CreateWebPushSubscriptionRequest, RequestId, WebPushConfigResponse,
    WebPushSubscriptionListResponse, WebPushSubscriptionSummary, WebPushTestResponse,
};

impl Client {
    pub async fn config(&self) -> Result<BrowserConfig, ApiError> {
        self.get("/api/v1/browser/config").await
    }
    pub async fn login(&self, username: &str, password: &str) -> Result<AuthResult, ApiError> {
        let body =
            serde_json::to_string(&serde_json::json!({"username":username,"password":password}))
                .map_err(|_| ApiError::Invalid)?;
        self.request("POST", "/api/v1/browser/login", Some(body), false)
            .await
    }
    pub async fn me(&self) -> Result<AuthState, ApiError> {
        self.get("/api/v1/browser/me").await
    }
    pub async fn logout(&self) -> Result<AuthResult, ApiError> {
        self.post("/api/v1/browser/logout", &()).await
    }
    pub async fn push_config(&self) -> Result<WebPushConfigResponse, ApiError> {
        self.get("/api/v1/browser/push/config").await
    }
    pub async fn push_subscriptions(&self) -> Result<WebPushSubscriptionListResponse, ApiError> {
        self.get("/api/v1/browser/push/subscriptions").await
    }
    pub async fn create_push_subscription(
        &self,
        request: &CreateWebPushSubscriptionRequest,
    ) -> Result<WebPushSubscriptionSummary, ApiError> {
        self.post("/api/v1/browser/push/subscriptions", request)
            .await
    }
    pub async fn delete_push_subscription(&self, id: RequestId) -> Result<(), ApiError> {
        let _: serde_json::Value = self
            .delete(&format!("/api/v1/browser/push/subscriptions/{id}"))
            .await?;
        Ok(())
    }
    pub async fn send_test_push(&self) -> Result<WebPushTestResponse, ApiError> {
        self.post("/api/v1/browser/push/test", &()).await
    }
}
