use crate::ActorId;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const fn default_true() -> bool {
    true
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDestinationKind {
    Ntfy,
    Webhook,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotificationDestinationSource {
    Dynamic,
    Static,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NotificationAuthMode {
    #[default]
    None,
    Bearer,
    CustomHeader {
        header: String,
    },
    HmacSha256 {
        header: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotificationDestinationInput {
    pub id: String,
    pub label: String,
    pub kind: NotificationDestinationKind,
    pub url: String,
    #[serde(default)]
    pub shared: bool,
    #[serde(default)]
    pub users: BTreeSet<ActorId>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub credential_id: Option<String>,
    #[serde(default)]
    pub auth_mode: NotificationAuthMode,
    #[serde(default)]
    pub default_headers: BTreeMap<String, String>,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "wire DTO matches API contract"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationDestinationRecord {
    pub id: String,
    pub label: String,
    pub kind: NotificationDestinationKind,
    pub url: String,
    pub owner_id: Option<ActorId>,
    pub shared: bool,
    pub users: BTreeSet<ActorId>,
    pub enabled: bool,
    pub credential_id: Option<String>,
    pub auth_mode: NotificationAuthMode,
    pub default_headers: BTreeMap<String, String>,
    pub revision: Option<u64>,
    pub source: NotificationDestinationSource,
    pub read_only: bool,
    pub has_credential: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationTestResult {
    pub delivered: bool,
    pub status_code: Option<u16>,
    pub error: Option<String>,
}
