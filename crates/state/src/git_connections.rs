use gatehouse_wire::{
    ActorId, ForgeKind, ForgePermission, GitConnectionRecord, GitConnectionSource, ProfileId,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Persisted dynamic Git hosting connection stored under kind `"git_connections"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredGitConnection {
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
    pub created_at: u64,
    pub updated_at: u64,
}

impl StoredGitConnection {
    pub fn to_record(&self, revision: u64) -> GitConnectionRecord {
        GitConnectionRecord {
            id: self.id.clone(),
            label: self.label.clone(),
            kind: self.kind,
            repository: self.repository.clone(),
            api: self.api.clone(),
            actor: self.actor,
            profile: self.profile,
            permissions: self.permissions.clone(),
            api_credential_id: self.api_credential_id.clone(),
            push_credential_id: self.push_credential_id.clone(),
            push_username: self.push_username.clone(),
            api_username: self.api_username.clone(),
            reviewer_id: self.reviewer_id,
            enabled: self.enabled,
            revision: Some(revision),
            source: GitConnectionSource::Dynamic,
            read_only: false,
            has_api_credential: self.api_credential_id.is_some(),
            has_push_credential: self.push_credential_id.is_some(),
        }
    }
}

/// Links a local/scratch session to a published remote repository under kind `"session_published_repos"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionPublishedRepo {
    pub actor_id: ActorId,
    pub profile_id: ProfileId,
    pub repository: String,
}
