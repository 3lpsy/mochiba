use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{ActorId, EnsureValid, SessionId, ValidationErrors};

pub const MIN_CROSS_SESSION_GRANT_TTL_SECONDS: u64 = 60;
pub const MAX_CROSS_SESSION_GRANT_TTL_SECONDS: u64 = 7 * 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrossSessionPermission {
    ReadTranscript,
    ReadFiles,
    SendMessage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossSessionAccessGrant {
    pub source_session_id: SessionId,
    pub target_session_id: SessionId,
    pub owner_id: ActorId,
    pub permissions: BTreeSet<CrossSessionPermission>,
    pub created_by: ActorId,
    pub created_at_unix_seconds: u64,
    #[serde(default)]
    pub expires_at_unix_seconds: Option<u64>,
    #[serde(default)]
    pub revoked_at_unix_seconds: Option<u64>,
}

impl CrossSessionAccessGrant {
    pub fn is_active(&self, now_unix_seconds: u64) -> bool {
        self.revoked_at_unix_seconds.is_none()
            && self
                .expires_at_unix_seconds
                .is_none_or(|exp| now_unix_seconds < exp)
    }
}

impl EnsureValid for CrossSessionAccessGrant {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.merge(self.source_session_id.ensure_valid(), "source_session_id");
        builder.merge(self.target_session_id.ensure_valid(), "target_session_id");
        builder.require(
            self.source_session_id != self.target_session_id,
            "target_session_id",
            "invalid",
            "cannot grant cross-session access to self",
        );
        builder.merge(self.owner_id.ensure_valid(), "owner_id");
        builder.merge(self.created_by.ensure_valid(), "created_by");
        builder.require(
            !self.permissions.is_empty(),
            "permissions",
            "required",
            "at least one permission is required",
        );
        builder.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateCrossSessionGrant {
    pub target_session_id: SessionId,
    pub permissions: BTreeSet<CrossSessionPermission>,
    #[serde(default)]
    pub expires_in_seconds: Option<u64>,
}

impl EnsureValid for CreateCrossSessionGrant {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut builder = ValidationBuilder::default();
        builder.merge(self.target_session_id.ensure_valid(), "target_session_id");
        builder.require(
            !self.permissions.is_empty(),
            "permissions",
            "required",
            "at least one permission is required",
        );
        if let Some(ttl) = self.expires_in_seconds {
            builder.require(
                (MIN_CROSS_SESSION_GRANT_TTL_SECONDS..=MAX_CROSS_SESSION_GRANT_TTL_SECONDS)
                    .contains(&ttl),
                "expires_in_seconds",
                "out_of_range",
                "must be between 60 seconds and 7 days",
            );
        }
        builder.finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrossSessionGrantPage {
    pub items: Vec<CrossSessionAccessGrant>,
    pub next: Option<String>,
}
