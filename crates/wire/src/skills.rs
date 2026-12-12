use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{AssetKind, AssetPlacement};

/// Controls whether a remote catalog asset is pinned on save or re-fetched on session attach.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetRefreshPolicy {
    #[default]
    Manual,
    OnAttach,
}

/// Sanitized outcome of the latest upstream fetch attempt for a catalog asset.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AssetFetchStatus {
    #[default]
    Ok,
    Failed {
        attempted_at: u64,
        code: String,
        message: String,
    },
}

/// Compact per-file metadata referencing a content-addressed blob in `"asset_blobs"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedAssetFile {
    pub sha256: String,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum SkillSource {
    Inline {
        content: String,
    },
    Url {
        url: String,
    },
    Git {
        repository: String,
        revision: String,
        path: String,
    },
    Archive {
        url: String,
        #[serde(default)]
        path: String,
    },
    Oci {
        reference: String,
        #[serde(default)]
        path: String,
    },
}

impl SkillSource {
    pub fn is_remote(&self) -> bool {
        !matches!(self, Self::Inline { .. })
    }
}

fn default_asset_kind() -> AssetKind {
    AssetKind::Skill
}

fn default_asset_placement() -> AssetPlacement {
    AssetPlacement::Harness
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SkillDefinition {
    pub id: String,
    pub name: String,
    pub source: SkillSource,
    pub enabled: bool,
    #[serde(default = "default_asset_kind")]
    pub kind: AssetKind,
    #[serde(default = "default_asset_placement")]
    pub placement: AssetPlacement,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<String>,
    #[serde(default)]
    pub refresh_policy: AssetRefreshPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    #[serde(default)]
    pub is_approved: bool,
}

impl SkillDefinition {
    /// Construct a standard harness-placed skill definition with default remote asset fields.
    pub fn new_skill(
        id: impl Into<String>,
        name: impl Into<String>,
        source: SkillSource,
        enabled: bool,
    ) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            source,
            enabled,
            kind: AssetKind::Skill,
            placement: AssetPlacement::Harness,
            target: None,
            refresh_policy: AssetRefreshPolicy::Manual,
            credential_id: None,
            expected_sha256: None,
            is_approved: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CachedSkill {
    pub definition: SkillDefinition,
    pub content: String,
    #[serde(default)]
    pub is_content_truncated: bool,
    #[serde(default)]
    pub file_digests: BTreeMap<String, CachedAssetFile>,
    #[serde(default)]
    pub files: BTreeMap<String, Vec<u8>>,
    pub sha256: String,
    pub fetched_at: u64,
    #[serde(default)]
    pub last_fetch_status: AssetFetchStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolved_revision: Option<String>,
}
