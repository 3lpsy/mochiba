use crate::{ApiError, Catalog, Client, Document, Revision};
use gatehouse_wire::{CachedSkill, SkillDefinition};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Request payload for `POST /api/v1/skills/{id}/refetch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefetchSkillRequest {
    pub expected_revision: u64,
    #[serde(default)]
    pub approve_plugin_change: bool,
}

/// Response payload returned by `POST /api/v1/skills/{id}/refetch`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefetchSkillResponse {
    pub refreshed: bool,
    pub revision: u64,
    pub skill: CachedSkill,
}

impl Client {
    pub async fn skills(&self) -> Result<Vec<Document<CachedSkill>>, ApiError> {
        let mut rows = Vec::new();
        let mut path = "/api/v1/skills".to_owned();
        for _ in 0..100 {
            let page: Catalog<CachedSkill> = self.get(&path).await?;
            rows.extend(page.items);
            match page.next {
                Some(next) => {
                    path = format!("/api/v1/skills?after={}", crate::request::segment(&next)?);
                }
                None => return Ok(rows),
            }
        }
        Err(ApiError::InvalidResponse)
    }

    pub async fn put_skill(&self, request: &Revision<SkillDefinition>) -> Result<Value, ApiError> {
        self.put(
            &format!(
                "/api/v1/skills/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }

    pub async fn refetch_skill(
        &self,
        id: &str,
        revision: u64,
        approve_plugin_change: bool,
    ) -> Result<RefetchSkillResponse, ApiError> {
        let body = RefetchSkillRequest {
            expected_revision: revision,
            approve_plugin_change,
        };
        self.post(
            &format!("/api/v1/skills/{}/refetch", crate::request::segment(id)?),
            &body,
        )
        .await
    }

    pub async fn refresh_skill(
        &self,
        id: &str,
        revision: u64,
    ) -> Result<RefetchSkillResponse, ApiError> {
        self.refetch_skill(id, revision, false).await
    }
}
