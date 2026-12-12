use crate::{Access, CredentialRecord, Vault, VaultError, model::SecretPolicy};
use gatehouse_wire::{CredentialOwner, CredentialSubject};

impl Vault {
    pub async fn get(&self, access: Access, id: &str) -> Result<CredentialRecord, VaultError> {
        let (revision, stored) = self.load(id).await?;
        self.ensure_visible(access, stored.policy()).await?;
        Ok(stored.record(revision))
    }

    pub async fn list(&self, access: Access) -> Result<Vec<CredentialRecord>, VaultError> {
        self.user(access.actor_id).await?;
        let mut after = None;
        let mut output = Vec::new();
        loop {
            let page = self
                .store
                .list_page("credentials", after.as_deref(), 100)
                .await?;
            for document in page.documents {
                let stored: crate::model::StoredCredential =
                    serde_json::from_value(document.value)?;
                match self.ensure_visible(access, stored.policy()).await {
                    Ok(()) => output.push(stored.record(document.revision)),
                    Err(VaultError::Denied) => {}
                    Err(error) => return Err(error),
                }
                if output.len() > 1000 {
                    return Err(VaultError::Invalid("credential listing capacity"));
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(output)
    }

    async fn ensure_visible(
        &self,
        access: Access,
        policy: &SecretPolicy,
    ) -> Result<(), VaultError> {
        if self
            .ensure_manage(access, &policy.metadata.owner)
            .await
            .is_ok()
        {
            return Ok(());
        }
        self.user(access.actor_id).await?;
        if policy.metadata.owner != CredentialOwner::Server || !policy.metadata.is_active {
            return Err(VaultError::Denied);
        }
        let teams = self.active_teams(access.actor_id).await?;
        let now = crate::state::now()?;
        if policy.grants.iter().any(|grant| {
            grant.is_active
                && grant
                    .expires_at_unix_seconds
                    .is_none_or(|expiry| now < expiry)
                && match &grant.subject {
                    CredentialSubject::User(actor) => *actor == access.actor_id,
                    CredentialSubject::Team(team) => teams.contains(team),
                }
        }) {
            Ok(())
        } else {
            Err(VaultError::Denied)
        }
    }
}
