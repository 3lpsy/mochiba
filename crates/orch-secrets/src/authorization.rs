use gatehouse_wire::{
    ActorId, CredentialLease, CredentialOwner, CredentialPurpose, CredentialSubject, EnsureValid,
    HarnessKind, ProfileId, SessionId,
};

use crate::SecretError;

#[derive(Debug, Clone)]
pub struct CredentialUseGrant {
    pub subject: CredentialSubject,
    pub is_active: bool,
    pub expires_at_unix_seconds: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct CredentialPolicy {
    pub credential_id: String,
    pub version: u64,
    pub owner: CredentialOwner,
    pub is_active: bool,
    pub allowed_profiles: Vec<ProfileId>,
    pub allowed_harnesses: Vec<HarnessKind>,
    pub allowed_environment_names: Vec<String>,
    pub grants: Vec<CredentialUseGrant>,
    pub allowed_deliveries: Vec<(CredentialPurpose, String)>,
}

/// Current authority data from the broker, never caller-supplied membership claims.
#[derive(Debug, Clone)]
pub struct AccessFacts {
    pub actor_id: ActorId,
    pub is_actor_active: bool,
    pub active_team_ids: Vec<String>,
    pub is_profile_use_allowed: bool,
    pub is_workspace_use_allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SessionCredentialScope {
    pub actor_id: ActorId,
    pub session_id: SessionId,
    pub orchestrator_id: String,
    pub profile_id: ProfileId,
    pub harness: HarnessKind,
}

/// Re-evaluate current facts at dispatch and each redemption; empty allowlists deny.
pub fn authorize(
    lease: &CredentialLease,
    scope: &SessionCredentialScope,
    policy: &CredentialPolicy,
    facts: &AccessFacts,
    now: u64,
) -> Result<(), SecretError> {
    lease.ensure_valid().map_err(|_| SecretError::Invalid)?;
    if now >= lease.expires_at_unix_seconds || !policy.is_active {
        return Err(SecretError::Expired);
    }
    if lease.actor_id != scope.actor_id
        || lease.session_id != scope.session_id
        || lease.orchestrator_id != scope.orchestrator_id
        || lease.profile_id != scope.profile_id
        || lease.harness != scope.harness
        || lease.credential_id != policy.credential_id
        || lease.version != policy.version
        || facts.actor_id != scope.actor_id
        || !facts.is_actor_active
        || !facts.is_profile_use_allowed
        || !facts.is_workspace_use_allowed
        || !policy.allowed_profiles.contains(&scope.profile_id)
        || !policy.allowed_harnesses.contains(&scope.harness)
        || !policy
            .allowed_environment_names
            .contains(&lease.environment_name)
        || !policy
            .allowed_deliveries
            .contains(&(lease.purpose, lease.recipient.clone()))
    {
        return Err(SecretError::Denied);
    }
    let is_allowed = match policy.owner {
        CredentialOwner::User(owner) => owner == scope.actor_id,
        CredentialOwner::Server => policy.grants.iter().any(|grant| {
            grant.is_active
                && grant
                    .expires_at_unix_seconds
                    .is_none_or(|expiry| now < expiry)
                && match &grant.subject {
                    CredentialSubject::User(user) => *user == scope.actor_id,
                    CredentialSubject::Team(team) => facts.active_team_ids.contains(team),
                }
        }),
    };
    if is_allowed {
        Ok(())
    } else {
        Err(SecretError::Denied)
    }
}
