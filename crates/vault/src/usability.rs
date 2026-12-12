use crate::{Access, CredentialRecord, Vault, VaultError};
use gatehouse_wire::{ActorId, CredentialOwner, CredentialSubject};

impl Vault {
    /// Preview use without issuing a lease; management authority alone never permits use.
    pub async fn get_usable(
        &self,
        access: Access,
        id: &str,
    ) -> Result<CredentialRecord, VaultError> {
        let _guard = self.lock.lock().await;
        self.user(access.actor_id).await?;
        let (revision, stored) = self.load(id).await?;
        let policy = stored.into_policy();
        self.ensure_use(access, &policy).await?;
        Ok(CredentialRecord {
            revision,
            source: None,
            version: policy.version,
            value_version: policy.value_version(),
            value_origin: policy.value_origin(),
            api_value_version: policy.api_value_version(),
            metadata: policy.metadata,
        })
    }

    /// Returns whether an actor currently holds active, unexpired use access to a credential.
    pub async fn is_credential_authorized_for_actor(
        &self,
        actor_id: ActorId,
        credential_id: &str,
    ) -> Result<bool, VaultError> {
        let _guard = self.lock.lock().await;
        let now = crate::state::now()?;
        self.is_credential_authorized_for_actor_locked(actor_id, credential_id, now)
            .await
    }

    pub(crate) async fn is_credential_authorized_for_actor_locked(
        &self,
        actor_id: ActorId,
        credential_id: &str,
        now: u64,
    ) -> Result<bool, VaultError> {
        match self.user(actor_id).await {
            Ok(_) => {}
            Err(VaultError::Denied) => return Ok(false),
            Err(error) => return Err(error),
        }
        let (_, stored) = match self.load(credential_id).await {
            Ok(loaded) => loaded,
            Err(VaultError::Missing) => return Ok(false),
            Err(error) => return Err(error),
        };
        let policy = stored.policy();
        if !policy.metadata.is_active {
            return Ok(false);
        }
        Ok(match &policy.metadata.owner {
            CredentialOwner::User(owner) => *owner == actor_id,
            CredentialOwner::Server => {
                let teams = self.active_teams(actor_id).await?;
                policy.grants.iter().any(|grant| {
                    grant.is_active
                        && grant
                            .expires_at_unix_seconds
                            .is_none_or(|expiry| now < expiry)
                        && match &grant.subject {
                            CredentialSubject::User(user) => *user == actor_id,
                            CredentialSubject::Team(team) => teams.contains(team),
                        }
                })
            }
        })
    }

    pub(crate) async fn ensure_use(
        &self,
        access: Access,
        policy: &crate::model::SecretPolicy,
    ) -> Result<(), VaultError> {
        if !policy.metadata.is_active {
            return Err(VaultError::Denied);
        }
        let now = crate::state::now()?;
        let is_allowed = match &policy.metadata.owner {
            CredentialOwner::User(owner) => *owner == access.actor_id,
            CredentialOwner::Server => {
                let teams = self.active_teams(access.actor_id).await?;
                policy.grants.iter().any(|grant| {
                    grant.is_active
                        && grant
                            .expires_at_unix_seconds
                            .is_none_or(|expiry| now < expiry)
                        && match &grant.subject {
                            CredentialSubject::User(user) => *user == access.actor_id,
                            CredentialSubject::Team(team) => teams.contains(team),
                        }
                })
            }
        };
        if !is_allowed {
            return Err(VaultError::Denied);
        }
        Ok(())
    }
}
