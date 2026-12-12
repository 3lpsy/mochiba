use crate::{ApiError, Catalog, Client, Machine, Profile, SessionSummary, request::after};

impl Client {
    pub async fn catalog_all<T: serde::de::DeserializeOwned>(
        &self,
        kind: &str,
    ) -> Result<Vec<crate::Document<T>>, ApiError> {
        let mut rows = Vec::new();
        let mut cursor = None;
        for _ in 0..100 {
            let page = self.catalog::<T>(kind, cursor.as_deref()).await?;
            rows.extend(page.items);
            if rows.len() > 10_000 {
                return Err(ApiError::InvalidResponse);
            }
            if page.next.is_none() {
                return Ok(rows);
            }
            if page.next <= cursor {
                return Err(ApiError::InvalidResponse);
            }
            cursor = page.next;
        }
        Err(ApiError::InvalidResponse)
    }

    pub async fn catalog<T: serde::de::DeserializeOwned>(
        &self,
        kind: &str,
        cursor: Option<&str>,
    ) -> Result<Catalog<T>, ApiError> {
        if !matches!(kind, "sessions" | "profiles" | "machines" | "users") {
            return Err(ApiError::Invalid);
        }
        self.get(&after(&format!("/api/v1/catalog/{kind}"), cursor))
            .await
    }
    pub async fn sessions(
        &self,
        cursor: Option<&str>,
    ) -> Result<Catalog<SessionSummary>, ApiError> {
        self.get(&after("/api/v1/catalog/sessions", cursor)).await
    }
    pub async fn profiles(&self, cursor: Option<&str>) -> Result<Catalog<Profile>, ApiError> {
        self.get(&after("/api/v1/catalog/profiles", cursor)).await
    }
    pub async fn machines(&self, cursor: Option<&str>) -> Result<Catalog<Machine>, ApiError> {
        self.get(&after("/api/v1/catalog/machines", cursor)).await
    }
}
