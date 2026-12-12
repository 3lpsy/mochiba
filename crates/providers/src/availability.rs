use super::ProviderAccount;
use mochiba_state::{Gatehouse, Principal, ServerError, Versioned};
use serde_json::{Value, json};
use std::future::Future;

pub trait ProviderAvailability {
    fn is_account_credential_usable(
        &self,
        actor: &Principal,
        account: &ProviderAccount,
    ) -> impl Future<Output = Result<bool, ServerError>> + Send;
    fn provider_account_view(
        &self,
        actor: &Principal,
        record: Versioned<ProviderAccount>,
    ) -> impl Future<Output = Result<Value, ServerError>> + Send;
}

impl ProviderAvailability for Gatehouse {
    async fn is_account_credential_usable(
        &self,
        actor: &Principal,
        account: &ProviderAccount,
    ) -> Result<bool, ServerError> {
        match self
            .vault()?
            .get_usable(super::service::access(actor), &account.credential_id)
            .await
        {
            Ok(_) => Ok(true),
            Err(
                gatehouse_vault::VaultError::Denied
                | gatehouse_vault::VaultError::Missing
                | gatehouse_vault::VaultError::Expired,
            ) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
    async fn provider_account_view(
        &self,
        actor: &Principal,
        record: Versioned<ProviderAccount>,
    ) -> Result<Value, ServerError> {
        let is_usable = self
            .is_account_credential_usable(actor, &record.value)
            .await?;
        let mut response = serde_json::to_value(record).map_err(|_| ServerError::Unavailable)?;
        response["is_credential_usable"] = json!(is_usable);
        Ok(response)
    }
}
