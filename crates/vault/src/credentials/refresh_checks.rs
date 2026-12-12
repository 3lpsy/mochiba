use crate::{Vault, VaultError, model::SecretPolicy};
use gatehouse_wire::{
    ActorId, AuthRefreshMetadata, CredentialOwner, CredentialPurpose, CredentialSubject,
    HarnessKind, ProfileId, SessionId, StartSessionEnvelope,
};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Deserialize)]
pub(super) struct SessionDoc {
    pub id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub start: StartSessionEnvelope,
    pub status: String,
    #[serde(default)]
    pub credential_requests: Vec<crate::LeaseRequest>,
}

#[derive(Deserialize)]
struct SessionProviderDoc {
    account_id: String,
    provider_id: String,
}

#[derive(Deserialize)]
struct AccountDoc {
    provider_id: String,
    enabled: bool,
    credential_id: String,
    allowed_profiles: Vec<ProfileId>,
}

#[derive(Deserialize)]
struct ProviderDoc {
    kind: String,
    enabled: bool,
}

#[derive(Deserialize)]
struct MachineDoc {
    id: String,
    profile_id: ProfileId,
    expires_at: u64,
    is_revoked: bool,
}

#[derive(Deserialize)]
struct ProfileDoc {
    id: ProfileId,
    enabled: bool,
    harnesses: BTreeSet<HarnessKind>,
}

impl Vault {
    pub(super) async fn load_session_for_refresh(
        &self,
        orchestrator_id: &str,
        metadata: &AuthRefreshMetadata,
        expected_recipient: &str,
    ) -> Result<SessionDoc, VaultError> {
        let doc = self
            .store
            .get("sessions", &metadata.session_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let session: SessionDoc = serde_json::from_value(doc.value)?;
        if session.id != metadata.session_id
            || session.machine_id != orchestrator_id
            || session.start.request.harness != metadata.harness
            || session.status == "preparing"
            || !session.credential_requests.iter().any(|req| {
                req.credential_id == metadata.credential_id
                    && req.purpose == CredentialPurpose::HarnessAuthFile
                    && req.environment_name == "HARNESS_AUTH_FILE"
                    && req.recipient == expected_recipient
            })
        {
            return Err(VaultError::Denied);
        }
        Ok(session)
    }

    pub(super) async fn verify_refresh_provider_binding(
        &self,
        session: &SessionDoc,
        metadata: &AuthRefreshMetadata,
        expected_provider_kind: &str,
        profile_id: ProfileId,
    ) -> Result<String, VaultError> {
        let binding_doc = self
            .store
            .get("session_providers", &session.id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let binding: SessionProviderDoc = serde_json::from_value(binding_doc.value)?;
        let account_doc = self
            .store
            .get("provider_accounts", &binding.account_id)
            .await?
            .ok_or(VaultError::Denied)?;
        let account: AccountDoc = serde_json::from_value(account_doc.value)?;
        if !account.enabled
            || account.provider_id != binding.provider_id
            || account.credential_id != metadata.credential_id
            || !account.allowed_profiles.contains(&profile_id)
        {
            return Err(VaultError::Denied);
        }
        let provider_doc = self
            .store
            .get("providers", &binding.provider_id)
            .await?
            .ok_or(VaultError::Denied)?;
        let provider: ProviderDoc = serde_json::from_value(provider_doc.value)?;
        if !provider.enabled || provider.kind != expected_provider_kind {
            return Err(VaultError::Denied);
        }
        Ok(binding.provider_id)
    }

    pub(super) async fn verify_refresh_machine_profile_and_actor(
        &self,
        orchestrator_id: &str,
        owner_id: ActorId,
        profile_id: ProfileId,
        harness: HarnessKind,
        now: u64,
    ) -> Result<(), VaultError> {
        let machine_doc = self
            .store
            .get("machines", orchestrator_id)
            .await?
            .ok_or(VaultError::Denied)?;
        let machine: MachineDoc = serde_json::from_value(machine_doc.value)?;
        if machine.id != orchestrator_id
            || machine.profile_id != profile_id
            || machine.is_revoked
            || now >= machine.expires_at
        {
            return Err(VaultError::Denied);
        }
        let profile_doc = self
            .store
            .get("profiles", &profile_id.to_string())
            .await?
            .ok_or(VaultError::Denied)?;
        let profile: ProfileDoc = serde_json::from_value(profile_doc.value)?;
        if profile.id != profile_id || !profile.enabled || !profile.harnesses.contains(&harness) {
            return Err(VaultError::Denied);
        }
        let user = self.user(owner_id).await?;
        if !user.principal.is_admin && !user.principal.profiles.contains(&profile_id) {
            return Err(VaultError::Denied);
        }
        Ok(())
    }

    pub(super) async fn ensure_refresh_owner_can_use(
        &self,
        policy: &SecretPolicy,
        owner_id: ActorId,
        now: u64,
    ) -> Result<(), VaultError> {
        let allowed = match policy.metadata.owner {
            CredentialOwner::User(owner) => owner == owner_id,
            CredentialOwner::Server => {
                let teams = self.active_teams(owner_id).await?;
                policy.grants.iter().any(|grant| {
                    grant.is_active
                        && grant
                            .expires_at_unix_seconds
                            .is_none_or(|expiry| now < expiry)
                        && match &grant.subject {
                            CredentialSubject::User(user) => *user == owner_id,
                            CredentialSubject::Team(team) => teams.contains(team),
                        }
                })
            }
        };
        if !allowed {
            return Err(VaultError::Denied);
        }
        Ok(())
    }
}
