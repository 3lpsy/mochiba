use gatehouse_wire::{
    ActorId, CredentialOwner, CredentialPurpose, CredentialSubject, HarnessKind, ProfileId,
    SessionId, StartSessionEnvelope,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Delivery {
    pub purpose: CredentialPurpose,
    pub recipient: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub revision: u64,
    pub version: u64,
    pub metadata: CredentialMetadata,
}
#[derive(Serialize)]
pub struct PutCredential {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    pub expected_revision: Option<u64>,
    pub metadata: CredentialMetadata,
    pub value: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UseGrant {
    pub subject: CredentialSubject,
    pub is_active: bool,
    pub expires_at_unix_seconds: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Team {
    pub id: String,
    pub name: String,
    pub members: BTreeSet<ActorId>,
    pub is_active: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TeamRecord {
    pub revision: u64,
    pub team: Team,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LeaseRequest {
    pub credential_id: String,
    pub session_id: SessionId,
    pub environment_name: String,
    pub purpose: CredentialPurpose,
    pub recipient: String,
    pub ttl_seconds: u64,
}
#[derive(Debug, Clone, Serialize)]
pub struct Launch {
    pub envelope: StartSessionEnvelope,
    pub credentials: Vec<LeaseRequest>,
}
