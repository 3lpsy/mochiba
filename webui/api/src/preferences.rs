use crate::{ApiError, Client, Revision};
use gatehouse_wire::{MyAccount, UserPreferences, UserPreferencesRecord};

impl Client {
    pub async fn search_threads(
        &self,
        query: &str,
        cursor: Option<&str>,
    ) -> Result<gatehouse_wire::ThreadSearchPage, ApiError> {
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        params.append_pair("q", query);
        if let Some(cursor) = cursor {
            params.append_pair("after", cursor);
        }
        self.get(&format!("/api/v1/me/thread-search?{}", params.finish()))
            .await
    }

    pub async fn notifications(&self) -> Result<gatehouse_wire::NotificationSettings, ApiError> {
        self.get("/api/v1/me/notifications").await
    }
    pub async fn save_notifications(
        &self,
        request: &Revision<Vec<gatehouse_wire::NotificationRule>>,
    ) -> Result<gatehouse_wire::NotificationSettings, ApiError> {
        self.put("/api/v1/me/notifications", request).await
    }

    pub async fn my_account(&self) -> Result<MyAccount, ApiError> {
        self.get("/api/v1/me/account").await
    }
    pub async fn my_preferences(&self) -> Result<UserPreferencesRecord, ApiError> {
        self.get("/api/v1/me/preferences").await
    }
    pub async fn save_my_preferences(
        &self,
        request: &Revision<UserPreferences>,
    ) -> Result<UserPreferencesRecord, ApiError> {
        self.put("/api/v1/me/preferences", request).await
    }
}
