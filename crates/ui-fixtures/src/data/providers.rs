use gatehouse_wire::{CredentialOwner, ProfileId, ProviderConnection, ProviderProtocol};
use serde::Serialize;

use crate::data::common::{
    SAMPLE_ACCOUNT_ID, SAMPLE_CREDENTIAL_ID, SAMPLE_SECOND_ACCOUNT_ID, Versioned, actor_id,
    profile_id,
};

#[derive(Debug, Clone, Serialize)]
pub struct ProviderModel {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Provider {
    pub is_destination_locked: bool,
    pub endpoints: Vec<ProviderConnection>,
    pub id: String,
    pub label: String,
    pub kind: String,
    pub enabled: bool,
    pub endpoint: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bedrock: Option<gatehouse_wire::BedrockConfig>,
    pub models: Vec<ProviderModel>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProviderAccount {
    pub id: String,
    pub label: String,
    pub provider_id: String,
    pub owner: CredentialOwner,
    pub enabled: bool,
    pub credential_id: String,
    pub allowed_profiles: Vec<ProfileId>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountResponse {
    pub revision: u64,
    pub value: ProviderAccount,
    pub is_credential_usable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AccountModels {
    pub account_id: String,
    pub provider_id: String,
    pub revision: u64,
    pub source: String,
    pub models: Vec<ProviderModel>,
    pub is_launch_supported: bool,
}

pub fn providers(populated: bool) -> Vec<Versioned<Provider>> {
    if !populated {
        return Vec::new();
    }
    vec![
        Versioned {
            revision: 2,
            value: Provider {
                is_destination_locked: true,
                endpoints: vec![ProviderConnection {
                    protocol: ProviderProtocol::AnthropicMessages,
                    url: "https://api.example.invalid/v1".to_owned(),
                }],
                id: "anthropic".to_owned(),
                label: "Anthropic".to_owned(),
                kind: "anthropic_api".to_owned(),
                enabled: true,
                endpoint: Some("https://api.example.invalid/v1".to_owned()),
                bedrock: None,
                models: vec![
                    ProviderModel {
                        id: "claude-sonnet-4".to_owned(),
                        label: "Claude Sonnet 4".to_owned(),
                    },
                    ProviderModel {
                        id: "claude-opus-4".to_owned(),
                        label: "Claude Opus 4".to_owned(),
                    },
                ],
            },
        },
        Versioned {
            revision: 1,
            value: Provider {
                is_destination_locked: true,
                endpoints: Vec::new(),
                id: "claude-sub".to_owned(),
                label: "Claude Subscription".to_owned(),
                kind: "claude_subscription".to_owned(),
                enabled: true,
                endpoint: None,
                bedrock: None,
                models: Vec::new(),
            },
        },
    ]
}

pub fn provider_accounts(populated: bool) -> Vec<AccountResponse> {
    if !populated {
        return Vec::new();
    }
    vec![AccountResponse {
        revision: 2,
        is_credential_usable: true,
        value: ProviderAccount {
            id: SAMPLE_ACCOUNT_ID.to_owned(),
            label: "Primary Claude".to_owned(),
            provider_id: "anthropic".to_owned(),
            owner: CredentialOwner::User(actor_id()),
            enabled: true,
            credential_id: SAMPLE_CREDENTIAL_ID.to_owned(),
            allowed_profiles: vec![profile_id()],
        },
    }]
}

pub fn multiple_provider_accounts() -> Vec<AccountResponse> {
    let mut accounts = provider_accounts(true);
    accounts.push(AccountResponse {
        revision: 1,
        is_credential_usable: true,
        value: ProviderAccount {
            id: SAMPLE_SECOND_ACCOUNT_ID.to_owned(),
            label: "Backup Claude".to_owned(),
            provider_id: "anthropic".to_owned(),
            owner: CredentialOwner::Server,
            enabled: true,
            credential_id: SAMPLE_CREDENTIAL_ID.to_owned(),
            allowed_profiles: vec![profile_id()],
        },
    });
    accounts
}

pub fn account_models() -> AccountModels {
    AccountModels {
        account_id: SAMPLE_ACCOUNT_ID.to_owned(),
        provider_id: "anthropic".to_owned(),
        revision: 2,
        source: "provider".to_owned(),
        models: vec![
            ProviderModel {
                id: "claude-sonnet-4".to_owned(),
                label: "Claude Sonnet 4".to_owned(),
            },
            ProviderModel {
                id: "claude-opus-4".to_owned(),
                label: "Claude Opus 4".to_owned(),
            },
        ],
        is_launch_supported: true,
    }
}
