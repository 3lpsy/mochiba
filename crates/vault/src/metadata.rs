use crate::{Access, CredentialMetadata, CredentialRecord, Vault, VaultError};

impl Vault {
    /// Policy-only edits retain the encrypted value and rotate its authorization version.
    pub async fn update_metadata(
        &self,
        access: Access,
        metadata: CredentialMetadata,
        expected_revision: u64,
    ) -> Result<CredentialRecord, VaultError> {
        let (revision, stored) = self.load(&metadata.id).await?;
        self.ensure_manage(access, &stored.policy().metadata.owner)
            .await?;
        if revision != expected_revision {
            return Err(VaultError::Conflict);
        }
        let value = self.decrypt(&stored)?;
        self.put_inner(
            access,
            metadata,
            value,
            stored.into_policy().source,
            Some(expected_revision),
            true,
        )
        .await
    }
}
