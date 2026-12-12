pub(crate) use crate::credential_row::StoredCredential;
use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, CredentialSubject, HarnessKind, ProfileId,
    SessionId,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy)]
pub struct Access {
    pub actor_id: ActorId,
    pub is_admin: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Delivery {
    pub purpose: CredentialPurpose,
    pub recipient: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<gatehouse_wire::GitCredentialBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<gatehouse_wire::AiCredentialBinding>,
    pub id: String,
    pub label: String,
    pub owner: CredentialOwner,
    pub is_active: bool,
    pub allowed_profiles: Vec<ProfileId>,
    pub allowed_harnesses: Vec<HarnessKind>,
    pub allowed_environment_names: Vec<String>,
    pub allowed_deliveries: Vec<Delivery>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CredentialRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub revision: u64,
    pub version: u64,
    /// Moves only when the sealed value is written, unlike `version`.
    pub value_version: u64,
    pub value_origin: ValueOrigin,
    /// The `value_version` of the last write through the API or seed; a refresh leaves it.
    pub api_value_version: u64,
    pub metadata: CredentialMetadata,
}

/// Who wrote the current sealed value: a client through the API or seed, or the server itself.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ValueOrigin {
    #[default]
    Api,
    Refresh,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseGrant {
    pub subject: CredentialSubject,
    pub is_active: bool,
    pub expires_at_unix_seconds: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub members: BTreeSet<ActorId>,
    pub is_active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TeamRecord {
    pub revision: u64,
    pub team: Team,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LeaseRequest {
    pub credential_id: String,
    pub session_id: SessionId,
    pub environment_name: String,
    pub purpose: CredentialPurpose,
    pub recipient: String,
    pub ttl_seconds: u64,
}

/// A sealed row binds this policy's stored document (`credential_row`). Until the legacy binding,
/// which re-serializes the struct, is removed, a later field is an `Option` omitted when absent.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct SecretPolicy {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub metadata: CredentialMetadata,
    pub version: u64,
    /// Absent on rows sealed before values were counted, which hold the first value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_version: Option<u64>,
    /// Absent on rows sealed before refreshes were told apart, which were all API writes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_origin: Option<ValueOrigin>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_value_version: Option<u64>,
    pub grants: Vec<UseGrant>,
}

impl SecretPolicy {
    pub(crate) fn value_version(&self) -> u64 {
        self.value_version.unwrap_or(1)
    }

    pub(crate) fn value_origin(&self) -> ValueOrigin {
        self.value_origin.unwrap_or_default()
    }

    pub(crate) fn api_value_version(&self) -> u64 {
        self.api_value_version.unwrap_or(self.value_version())
    }
}

impl StoredCredential {
    pub(crate) fn record(&self, revision: u64) -> CredentialRecord {
        let policy = self.policy();
        CredentialRecord {
            source: policy.source.clone(),
            revision,
            version: policy.version,
            value_version: policy.value_version(),
            value_origin: policy.value_origin(),
            api_value_version: policy.api_value_version(),
            metadata: policy.metadata.clone(),
        }
    }
}
