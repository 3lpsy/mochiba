use crate::{ActorId, ForgeKind, ForgePermission, ProfileId, RequestId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const fn default_true() -> bool {
    true
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitConnectionSource {
    Dynamic,
    Static,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitConnectionInput {
    pub id: String,
    pub label: String,
    pub kind: ForgeKind,
    pub repository: String,
    #[serde(default)]
    pub api: Option<String>,
    pub actor: ActorId,
    pub profile: ProfileId,
    pub permissions: BTreeSet<ForgePermission>,
    #[serde(default)]
    pub api_credential_id: Option<String>,
    #[serde(default)]
    pub push_credential_id: Option<String>,
    #[serde(default)]
    pub push_username: Option<String>,
    #[serde(default)]
    pub api_username: Option<String>,
    #[serde(default)]
    pub reviewer_id: Option<uuid::Uuid>,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "wire DTO matches API contract"
)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitConnectionRecord {
    pub id: String,
    pub label: String,
    pub kind: ForgeKind,
    pub repository: String,
    pub api: Option<String>,
    pub actor: ActorId,
    pub profile: ProfileId,
    pub permissions: BTreeSet<ForgePermission>,
    pub api_credential_id: Option<String>,
    pub push_credential_id: Option<String>,
    pub push_username: Option<String>,
    pub api_username: Option<String>,
    pub reviewer_id: Option<uuid::Uuid>,
    pub enabled: bool,
    pub revision: Option<u64>,
    pub source: GitConnectionSource,
    pub read_only: bool,
    pub has_api_credential: bool,
    pub has_push_credential: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PublishRepositoryRequest {
    pub request_id: RequestId,
    pub kind: ForgeKind,
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub repository: Option<String>,
    #[serde(default)]
    pub owner: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default = "default_true")]
    pub private: bool,
    pub branch: String,
    pub head: String,
    #[serde(default)]
    pub api_credential_id: Option<String>,
    #[serde(default)]
    pub push_credential_id: Option<String>,
    #[serde(default)]
    pub push_username: Option<String>,
    #[serde(default = "default_true")]
    pub create_connection: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishRepositoryResponse {
    pub repository: String,
    pub api: Option<String>,
    pub web_url: Option<String>,
    pub branch: String,
    pub head: String,
    pub connection_id: Option<String>,
}

/// Canonical delivery recipient string for host-scoped Git hosting credentials.
pub fn forge_host_recipient(host: &str) -> Result<String, &'static str> {
    let trimmed = host.trim().trim_end_matches('.').to_ascii_lowercase();
    if trimmed.is_empty()
        || trimmed.len() > 253
        || !trimmed
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b".-".contains(&byte))
    {
        return Err("invalid forge host");
    }
    Ok(format!("forge:{trimmed}"))
}

/// Returns whether two Git hosting hosts are identical or a known API/web provider pair.
pub fn is_git_host_affinity(left: &str, right: &str) -> bool {
    let a = left.trim().trim_end_matches('.').to_ascii_lowercase();
    let b = right.trim().trim_end_matches('.').to_ascii_lowercase();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    a == b
        || matches!(
            (a.as_str(), b.as_str()),
            ("api.github.com", "github.com")
                | ("github.com", "api.github.com")
                | ("api.bitbucket.org", "bitbucket.org")
                | ("bitbucket.org", "api.bitbucket.org")
        )
}

/// Returns canonical `forge:<host>` recipients including any paired provider host.
pub fn forge_host_recipients(host: &str) -> Result<Vec<String>, &'static str> {
    let primary = forge_host_recipient(host)?;
    let trimmed = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let mut recipients = vec![primary];
    let paired = match trimmed.as_str() {
        "api.github.com" => Some("forge:github.com"),
        "github.com" => Some("forge:api.github.com"),
        "api.bitbucket.org" => Some("forge:bitbucket.org"),
        "bitbucket.org" => Some("forge:api.bitbucket.org"),
        _ => None,
    };
    if let Some(alt) = paired {
        recipients.push(alt.to_owned());
    }
    Ok(recipients)
}
