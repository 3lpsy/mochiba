use crate::{Access, CredentialMetadata, CredentialRecord, Vault, VaultError};
use orch_runtime::SecretString;

impl Vault {
    /// Stores a managed credential unless the same policy and value are already stored, so a
    /// repeated declarative apply keeps its version and leases. Returns whether it wrote.
    pub async fn ensure_credential(
        &self,
        access: Access,
        metadata: CredentialMetadata,
        secret: SecretString,
    ) -> Result<(CredentialRecord, bool), VaultError> {
        let revision = match self.load(&metadata.id).await {
            Ok((revision, stored)) => {
                self.ensure_manage(access, &stored.policy().metadata.owner)
                    .await?;
                if stored.policy().source.is_none()
                    && stored.policy().metadata == metadata
                    && self.decrypt(&stored)?.expose_secret() == secret.expose_secret()
                {
                    return Ok((stored.record(revision), false));
                }
                Some(revision)
            }
            Err(VaultError::Missing) => None,
            Err(error) => return Err(error),
        };
        let record = self.put(access, metadata, secret, revision).await?;
        Ok((record, true))
    }
}
