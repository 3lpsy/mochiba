use crate::{Access, Vault, VaultError, model::StoredCredential};
use orch_runtime::SecretString;
use std::{collections::BTreeMap, path::Path, sync::Arc};

impl Vault {
    pub fn with_provider_env(self) -> Result<Self, VaultError> {
        match std::env::var_os("MOCHIBA_SECRET_PROVIDERS") {
            Some(path) => self.with_providers(Path::new(&path)),
            None => Ok(self),
        }
    }

    pub fn with_providers(mut self, path: &Path) -> Result<Self, VaultError> {
        self.providers = Arc::new(
            secret_providers::SecretProviders::load(path)
                .map_err(|_| VaultError::Invalid("invalid secret provider configuration"))?,
        );
        Ok(self)
    }

    pub async fn available_sources(
        &self,
        access: Access,
    ) -> Result<BTreeMap<&str, secret_providers::ProviderKind>, VaultError> {
        self.ensure_manage(access, &gatehouse_wire::CredentialOwner::Server)
            .await?;
        Ok(self.providers.entries().collect())
    }

    pub(crate) async fn resolve_external(
        &self,
        stored: &StoredCredential,
        alias: &str,
    ) -> Result<SecretString, VaultError> {
        // Authenticate the binding and grants before contacting the provider.
        self.decrypt(stored)?;
        let mut value = self
            .providers
            .resolve(alias)
            .await
            .map_err(|_| VaultError::Provider)?;
        let secret = SecretString::new(std::mem::take(&mut *value));
        crate::credentials::validate_value(&stored.policy().metadata, &secret)?;
        Ok(secret)
    }
}
