use std::collections::BTreeSet;

use gatehouse_store::Change;
use gatehouse_wire::{EnsureValid, ProfileId};

use crate::{Access, Vault, VaultError};

impl Vault {
    /// Stage encrypted scope changes for the caller's atomic profile-copy transaction.
    pub async fn prepare_profile_copy(
        &self,
        access: Access,
        source: ProfileId,
        target: ProfileId,
        credential_ids: &BTreeSet<String>,
    ) -> Result<Vec<Change>, VaultError> {
        source.ensure_valid().map_err(|_| VaultError::Denied)?;
        target.ensure_valid().map_err(|_| VaultError::Denied)?;
        let actor = self.user(access.actor_id).await?;
        if !access.is_admin
            || !actor.principal.is_admin
            || source == target
            || credential_ids.len() > 256
            || self
                .store
                .get("profiles", &source.to_string())
                .await?
                .is_none()
            || self
                .store
                .get("profiles", &target.to_string())
                .await?
                .is_some()
        {
            return Err(VaultError::Denied);
        }
        let mut changes = Vec::new();
        for id in credential_ids {
            let (revision, stored) = self.load(id).await?;
            self.ensure_manage(access, &stored.policy().metadata.owner)
                .await?;
            if !stored.policy().metadata.allowed_profiles.contains(&source) {
                return Err(VaultError::Denied);
            }
            let value = self.decrypt(&stored)?;
            let mut policy = stored.into_policy();
            policy.metadata.allowed_profiles.push(target);
            policy.metadata.ensure_valid()?;
            // Adding a profile does not change the secret value or invalidate existing leases.
            let updated = self.encrypt(policy, &value)?;
            changes.push(Change {
                kind: "credentials".into(),
                id: id.clone(),
                expected_revision: Some(revision),
                value: Some(serde_json::to_value(updated)?),
            });
        }
        Ok(changes)
    }
}
