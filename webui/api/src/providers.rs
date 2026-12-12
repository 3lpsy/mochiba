use crate::{Accepted, ApiError, Client, Revision, Versioned};
use gatehouse_wire::{CredentialOwner, ProfileId, StartSessionEnvelope};
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderModel {
    pub id: String,
    pub label: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provider {
    #[serde(default, skip_serializing)]
    pub is_destination_locked: bool,
    #[serde(default)]
    pub endpoints: Vec<gatehouse_wire::ProviderConnection>,
    pub id: String,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bedrock: Option<gatehouse_wire::BedrockConfig>,
    pub models: Vec<ProviderModel>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAccount {
    #[serde(default, skip_serializing)]
    pub is_credential_usable: bool,
    pub id: String,
    pub label: String,
    pub provider_id: String,
    pub owner: CredentialOwner,
    pub enabled: bool,
    pub credential_id: String,
    pub allowed_profiles: Vec<ProfileId>,
}
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct AccountModels {
    pub account_id: String,
    pub provider_id: String,
    pub revision: u64,
    pub source: String,
    pub models: Vec<ProviderModel>,
    pub is_launch_supported: bool,
}
impl Client {
    pub async fn providers(&self) -> Result<Vec<Versioned<Provider>>, ApiError> {
        self.get("/api/v1/providers").await
    }
    pub async fn provider_accounts(&self) -> Result<Vec<Versioned<ProviderAccount>>, ApiError> {
        let rows: Vec<AccountResponse> = self.get("/api/v1/provider-accounts").await?;
        Ok(rows.into_iter().map(AccountResponse::record).collect())
    }
    pub async fn account_models(&self, id: &str) -> Result<AccountModels, ApiError> {
        self.get(&format!(
            "/api/v1/provider-accounts/{}/models",
            crate::request::segment(id)?
        ))
        .await
    }
    pub async fn put_provider(
        &self,
        request: &Revision<Provider>,
    ) -> Result<Versioned<Provider>, ApiError> {
        self.put(
            &format!(
                "/api/v1/providers/{}",
                crate::request::segment(&request.value.id)?
            ),
            request,
        )
        .await
    }
    pub async fn put_provider_account(
        &self,
        request: &Revision<ProviderAccount>,
    ) -> Result<Versioned<ProviderAccount>, ApiError> {
        let response: AccountResponse = self
            .put(
                &format!(
                    "/api/v1/provider-accounts/{}",
                    crate::request::segment(&request.value.id)?
                ),
                request,
            )
            .await?;
        Ok(response.record())
    }
    pub async fn start_with_provider(
        &self,
        machine: &str,
        envelope: &StartSessionEnvelope,
        account_id: &str,
    ) -> Result<Accepted, ApiError> {
        self.post(
            &format!(
                "/api/v1/machines/{}/sessions-with-provider",
                crate::request::segment(machine)?
            ),
            &serde_json::json!({"envelope":envelope,"account_id":account_id}),
        )
        .await
    }
}

#[derive(Deserialize)]
struct AccountResponse {
    revision: u64,
    value: ProviderAccount,
    #[serde(default)]
    is_credential_usable: bool,
}
impl AccountResponse {
    fn record(self) -> Versioned<ProviderAccount> {
        let mut value = self.value;
        value.is_credential_usable = self.is_credential_usable;
        Versioned {
            revision: self.revision,
            value,
        }
    }
}
#[cfg(test)]
#[path = "providers/tests.rs"]
mod tests;
