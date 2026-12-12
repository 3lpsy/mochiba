use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{ActorId, EnsureValid, SessionId, ValidationErrors};

pub const MAX_AUDIT_TARGET_ID_BYTES: usize = 128;
pub const MAX_AUDIT_GRANT_ID_BYTES: usize = 256;
pub const MAX_AUDIT_DETAIL_BYTES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialAuditAction {
    TeamCreated,
    TeamUpdated,
    TeamMembersChanged,
    TeamDeleted,
    CredentialCreated,
    CredentialRotated,
    CredentialUpdated,
    CredentialActivated,
    CredentialDeactivated,
    CredentialDeleted,
    GrantCreated,
    GrantUpdated,
    GrantDeactivated,
    LeaseIssued,
    LeaseRedeemed,
    LeaseRevoked,
    SessionRevoked,
    McpServerSaved,
    McpServerApproved,
    McpServerDeleted,
    McpServerInjected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialAuditTargetKind {
    Team,
    Credential,
    Grant,
    Lease,
    Session,
    User,
    McpServer,
}

/// Append-only metadata record for credential, team, grant, lease, and revocation events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialAuditRecord {
    pub id: String,
    pub recorded_at: u64,
    pub actor_user_id: ActorId,
    pub action: CredentialAuditAction,
    pub target_kind: CredentialAuditTargetKind,
    pub target_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<SessionId>,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialAuditPage {
    pub items: Vec<CredentialAuditRecord>,
    pub next: Option<String>,
}

impl EnsureValid for CredentialAuditRecord {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.id, "id", MAX_AUDIT_TARGET_ID_BYTES);
        validation.require(
            self.id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte)),
            "id",
            "invalid",
            "must be an ASCII identifier",
        );
        validation.require(
            self.recorded_at > 0,
            "recorded_at",
            "invalid",
            "must be positive",
        );
        validation.merge(self.actor_user_id.ensure_valid(), "actor_user_id");
        validation.text(&self.target_id, "target_id", MAX_AUDIT_TARGET_ID_BYTES);
        validation.require(
            !self.target_id.chars().any(char::is_control),
            "target_id",
            "invalid",
            "must not contain control characters",
        );
        if let Some(grant_id) = &self.grant_id {
            validation.text(grant_id, "grant_id", MAX_AUDIT_GRANT_ID_BYTES);
            validation.require(
                !grant_id.chars().any(char::is_control),
                "grant_id",
                "invalid",
                "must not contain control characters",
            );
        }
        if let Some(session_id) = self.session_id {
            validation.merge(session_id.ensure_valid(), "session_id");
        }
        validation.require(
            self.detail.len() <= MAX_AUDIT_DETAIL_BYTES
                && !self.detail.chars().any(char::is_control),
            "detail",
            "invalid",
            "must be bounded printable text",
        );
        validation.finish()
    }
}
