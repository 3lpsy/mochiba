use super::{Provider, ProviderAccount};
use mochiba_state::{Gatehouse, ServerError};
use std::future::Future;

pub trait ProviderBindings {
    fn ensure_unbound_credentials(
        &self,
        actor: &mochiba_state::Principal,
        credentials: &[gatehouse_vault::LeaseRequest],
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn is_provider_destination_locked(
        &self,
        id: &str,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
    fn provider_destination_locks(
        &self,
    ) -> impl Future<Output = Result<std::collections::BTreeSet<String>, ServerError>> + Send;
}

impl ProviderBindings for Gatehouse {
    async fn ensure_unbound_credentials(
        &self,
        actor: &mochiba_state::Principal,
        credentials: &[gatehouse_vault::LeaseRequest],
    ) -> Result<(), ServerError> {
        for request in credentials {
            let credential = self
                .vault()?
                .get(super::service::access(actor), &request.credential_id)
                .await?;
            if credential.metadata.ai.is_some() {
                return Err(ServerError::Forbidden);
            }
        }
        Ok(())
    }
    async fn is_provider_destination_locked(&self, id: &str) -> Result<bool, ServerError> {
        Ok(self.provider_destination_locks().await?.contains(id))
    }
    async fn provider_destination_locks(
        &self,
    ) -> Result<std::collections::BTreeSet<String>, ServerError> {
        let mut locked = std::collections::BTreeSet::new();
        for kind in ["provider_accounts", "credentials"] {
            let mut after = None;
            loop {
                let page = self.store.list_page(kind, after.as_deref(), 100).await?;
                for document in page.documents {
                    if kind == "provider_accounts" {
                        let account: ProviderAccount = serde_json::from_value(document.value)
                            .map_err(|_| ServerError::Unavailable)?;
                        locked.insert(account.provider_id);
                    } else if let Some(provider) = document
                        .value
                        .pointer("/policy/metadata/ai/provider_id")
                        .and_then(serde_json::Value::as_str)
                    {
                        locked.insert(provider.to_owned());
                    }
                }
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
        }
        Ok(locked)
    }
}
pub(super) async fn ensure_provider_destination(
    server: &Gatehouse,
    provider: &Provider,
) -> Result<(), ServerError> {
    let Some(old) = server.store.get("providers", &provider.id).await? else {
        return Ok(());
    };
    let old: Provider = serde_json::from_value(old.value).map_err(|_| ServerError::Unavailable)?;
    if old.kind == provider.kind
        && old.endpoint == provider.endpoint
        && old.endpoints == provider.endpoints
        && old.bedrock == provider.bedrock
    {
        return Ok(());
    }
    if server.is_provider_destination_locked(&provider.id).await? {
        tracing::warn!(target: "gatehouse_server::providers::bindings",
            provider_id = provider.id,
            "provider endpoint or protocol change rejected because credentials or accounts reference it"
        );
        return Err(ServerError::Conflict);
    }
    Ok(())
}
