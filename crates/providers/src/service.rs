use super::{Provider, ProviderAccount};
use crate::bindings::ensure_provider_destination;
use gatehouse_wire::CredentialOwner;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, Versioned};
use std::future::Future;

pub trait ProviderService {
    fn put_provider(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        provider: Provider,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn put_provider_account(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        account: ProviderAccount,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn visible_provider_account(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Versioned<ProviderAccount>, ServerError>> + Send;
    fn provider_accounts(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<Versioned<ProviderAccount>>, ServerError>> + Send;
    fn providers(
        &self,
        actor: &Principal,
    ) -> impl Future<Output = Result<Vec<Versioned<Provider>>, ServerError>> + Send;
}

impl ProviderService for Gatehouse {
    async fn put_provider(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        mut provider: Provider,
    ) -> Result<(), ServerError> {
        actor.ensure_admin()?;
        let prefix = if !provider.endpoints.is_empty() || provider.endpoint.is_some() {
            "gatehouse/".to_owned()
        } else {
            format!("{}/", provider.kind.opencode_id())
        };
        for model in &mut provider.models {
            model.id = model
                .id
                .strip_prefix(&prefix)
                .unwrap_or(&model.id)
                .to_owned();
        }
        provider.ensure_valid()?;
        let _guard = self.mutation.lock().await;
        let _vault_guard = match &self.vault {
            Some(vault) => Some(vault.provider_mutation_guard().await),
            None => None,
        };
        ensure_provider_destination(self, &provider).await?;
        self.save("providers", &provider.id, revision, &provider)
            .await
    }
    async fn put_provider_account(
        &self,
        actor: &Principal,
        revision: Option<u64>,
        account: ProviderAccount,
    ) -> Result<(), ServerError> {
        account.ensure_valid()?;
        ensure_manage(actor, &account.owner)?;
        let _guard = self.mutation.lock().await;
        let mut is_legacy_allowed = false;
        if let Some(existing) = self.store.get("provider_accounts", &account.id).await? {
            let existing: ProviderAccount =
                serde_json::from_value(existing.value).map_err(|_| ServerError::Unavailable)?;
            ensure_manage(actor, &existing.owner)?;
            is_legacy_allowed = existing.credential_id == account.credential_id
                && existing.provider_id == account.provider_id;
            if existing.owner != account.owner {
                return Err(ServerError::Forbidden);
            }
        }
        let (_, provider): (_, Provider) = self.document("providers", &account.provider_id).await?;
        if !provider.enabled && account.enabled {
            return Err(ServerError::Conflict);
        }
        let credential = self
            .vault()?
            .get(access(actor), &account.credential_id)
            .await?;
        provider.ensure_credential(&credential.metadata, is_legacy_allowed)?;
        if credential.metadata.owner != account.owner {
            return Err(ServerError::Forbidden);
        }
        for id in &account.allowed_profiles {
            if !actor.is_profile_allowed(*id) || !credential.metadata.allowed_profiles.contains(id)
            {
                return Err(ServerError::Forbidden);
            }
            let (_, profile): (_, Profile) = self.document("profiles", &id.to_string()).await?;
            if !profile.enabled
                || !profile.harnesses.iter().any(|h| {
                    provider.is_harness_supported(*h)
                        && credential.metadata.allowed_harnesses.contains(h)
                        && provider.environment_for(*h).is_some_and(|name| {
                            credential
                                .metadata
                                .allowed_environment_names
                                .iter()
                                .any(|env| env == name)
                        })
                })
            {
                return Err(ServerError::Invalid);
            }
        }
        if let Some((gatehouse_wire::CredentialPurpose::HarnessAuthFile, recipient)) =
            provider.kind.delivery()
            && !credential
                .metadata
                .allowed_deliveries
                .iter()
                .any(|delivery| {
                    delivery.purpose == gatehouse_wire::CredentialPurpose::HarnessAuthFile
                        && delivery.recipient == recipient
                })
        {
            return Err(ServerError::Invalid);
        }
        self.save("provider_accounts", &account.id, revision, &account)
            .await
    }
    async fn visible_provider_account(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Versioned<ProviderAccount>, ServerError> {
        mochiba_state::service::ensure_name(id)?;
        let (document, account): (_, ProviderAccount) =
            self.document("provider_accounts", id).await?;
        if matches!(account.owner, CredentialOwner::User(owner) if owner != actor.actor_id) {
            return Err(ServerError::Forbidden);
        }
        if !account
            .allowed_profiles
            .iter()
            .any(|id| actor.is_profile_allowed(*id))
        {
            return Err(ServerError::Forbidden);
        }
        self.vault()?
            .get(access(actor), &account.credential_id)
            .await?;
        Ok(Versioned {
            revision: document.revision,
            value: account,
        })
    }
    async fn provider_accounts(
        &self,
        actor: &Principal,
    ) -> Result<Vec<Versioned<ProviderAccount>>, ServerError> {
        let mut output = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page("provider_accounts", after.as_deref(), 100)
                .await?;
            for doc in page.documents {
                match self.visible_provider_account(actor, &doc.id).await {
                    Ok(account) => output.push(account),
                    Err(ServerError::Forbidden | ServerError::NotFound) => {}
                    Err(error) => return Err(error),
                }
                if output.len() > 1000 {
                    return Err(ServerError::Unavailable);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(output)
    }
    async fn providers(&self, actor: &Principal) -> Result<Vec<Versioned<Provider>>, ServerError> {
        let mut output = Vec::new();
        let mut after = None;
        loop {
            let page = self
                .store
                .list_page("providers", after.as_deref(), 100)
                .await?;
            for doc in page.documents {
                let value: Provider =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                if value.enabled || actor.is_admin {
                    output.push(Versioned {
                        revision: doc.revision,
                        value,
                    });
                }
                if output.len() > 1000 {
                    return Err(ServerError::Unavailable);
                }
            }
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(output)
    }
}

pub fn access(actor: &Principal) -> gatehouse_vault::Access {
    gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    }
}
fn ensure_manage(actor: &Principal, owner: &CredentialOwner) -> Result<(), ServerError> {
    match owner {
        CredentialOwner::User(id) if *id == actor.actor_id => Ok(()),
        CredentialOwner::Server if actor.is_admin => Ok(()),
        _ => Err(ServerError::Forbidden),
    }
}
