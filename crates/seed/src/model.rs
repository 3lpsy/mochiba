use crate::{SeedError, files};
use gatehouse_vault::{CredentialMetadata, Delivery, UseGrant};
use gatehouse_wire::{ActorId, AiCredentialBinding, CredentialOwner, HarnessKind, ProfileId};
use mochiba_providers::{Provider, ProviderAccount};
use mochiba_state::{Principal, Profile};
use serde::Deserialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

const MAX_RECORDS: usize = 64;

/// One deployment's declared records. Profiles and providers use their route's `value` shape.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SeedFile {
    #[serde(default)]
    pub oidc_link: Option<OidcLink>,
    #[serde(default)]
    pub profiles: Vec<Profile>,
    #[serde(default)]
    pub providers: Vec<Provider>,
    #[serde(default)]
    pub credentials: Vec<Credential>,
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub users: Vec<ServiceUser>,
    #[serde(default)]
    pub api_tokens: Vec<ApiToken>,
}

/// A password-less account for a machine client; it signs in only with a seeded token.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServiceUser {
    pub id: ActorId,
    pub username: String,
    #[serde(default)]
    pub is_admin: bool,
    #[serde(default)]
    pub profiles: BTreeSet<ProfileId>,
    #[serde(default)]
    pub targets: BTreeSet<String>,
    #[serde(default = "enabled")]
    pub enabled: bool,
}

/// A non-expiring API token for a declared user whose secret is `value_file`'s content.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApiToken {
    pub user_id: ActorId,
    #[serde(default = "default_label")]
    pub label: String,
    pub value_file: PathBuf,
}

fn default_label() -> String {
    "default".to_owned()
}

/// The identity that signs in as the bootstrap administrator.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OidcLink {
    pub issuer: String,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub subject_file: Option<PathBuf>,
}

/// A server-owned AI credential whose value is read from `value_file`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Credential {
    pub id: String,
    pub label: String,
    pub value_file: PathBuf,
    pub ai: AiCredentialBinding,
    #[serde(default = "enabled")]
    pub is_active: bool,
    pub allowed_profiles: Vec<ProfileId>,
    pub allowed_harnesses: Vec<HarnessKind>,
    pub allowed_environment_names: Vec<String>,
    pub allowed_deliveries: Vec<Delivery>,
    #[serde(default)]
    pub grants: Vec<UseGrant>,
}

/// A server-owned provider account.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub provider_id: String,
    pub credential_id: String,
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub allowed_profiles: Vec<ProfileId>,
}

fn enabled() -> bool {
    true
}

impl SeedFile {
    pub fn read(path: &Path) -> Result<Self, SeedError> {
        Self::parse(&files::read(path, files::MAX_SEED_BYTES)?)
    }

    pub fn parse(text: &str) -> Result<Self, SeedError> {
        let file: Self =
            toml::from_str(text).map_err(|error| SeedError::Format(error.message().to_owned()))?;
        file.ensure_valid()?;
        Ok(file)
    }

    /// Shape checks only; each service function validates its own record when it is applied.
    fn ensure_valid(&self) -> Result<(), SeedError> {
        ensure_distinct(self.profiles.iter().map(|profile| profile.id.to_string()))?;
        ensure_distinct(self.providers.iter().map(|provider| provider.id.clone()))?;
        ensure_distinct(self.credentials.iter().map(|record| record.id.clone()))?;
        ensure_distinct(self.accounts.iter().map(|account| account.id.clone()))?;
        ensure_distinct(self.users.iter().map(|user| user.id.to_string()))?;
        ensure_distinct(
            self.api_tokens
                .iter()
                .map(|token| format!("{}:{}", token.user_id, token.label)),
        )?;
        if let Some(token) = self
            .api_tokens
            .iter()
            .find(|token| !self.users.iter().any(|user| user.id == token.user_id))
        {
            return Err(SeedError::record(
                "api_token",
                &format!("{}:{}", token.user_id, token.label),
                &"its user_id is not declared in [[users]]",
            ));
        }
        if self
            .credentials
            .iter()
            .any(|credential| credential.grants.len() > MAX_RECORDS)
        {
            return Err(SeedError::Invalid("too many grants on one credential"));
        }
        match &self.oidc_link {
            Some(link) if link.subject.is_some() == link.subject_file.is_some() => Err(
                SeedError::Invalid("oidc_link takes exactly one of subject and subject_file"),
            ),
            _ => Ok(()),
        }
    }
}

fn ensure_distinct(ids: impl Iterator<Item = String>) -> Result<(), SeedError> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !seen.insert(id) {
            return Err(SeedError::Invalid("an id is declared twice"));
        }
    }
    if seen.len() > MAX_RECORDS {
        return Err(SeedError::Invalid("too many records of one kind"));
    }
    Ok(())
}

impl OidcLink {
    pub(crate) fn subject(&self) -> Result<String, SeedError> {
        match (&self.subject, &self.subject_file) {
            (Some(subject), None) => Ok(subject.clone()),
            (None, Some(path)) => files::read_value(path, 4096),
            _ => Err(SeedError::Invalid(
                "oidc_link takes exactly one of subject and subject_file",
            )),
        }
    }
}

impl Credential {
    pub(crate) fn metadata(&self) -> CredentialMetadata {
        CredentialMetadata {
            git: None,
            ai: Some(self.ai.clone()),
            id: self.id.clone(),
            label: self.label.clone(),
            owner: CredentialOwner::Server,
            is_active: self.is_active,
            allowed_profiles: self.allowed_profiles.clone(),
            allowed_harnesses: self.allowed_harnesses.clone(),
            allowed_environment_names: self.allowed_environment_names.clone(),
            allowed_deliveries: self.allowed_deliveries.clone(),
        }
    }
}

impl ServiceUser {
    pub(crate) fn principal(&self) -> Principal {
        Principal {
            actor_id: self.id,
            is_admin: self.is_admin,
            profiles: self.profiles.clone(),
            targets: self.targets.clone(),
        }
    }
}

impl Account {
    pub(crate) fn record(&self) -> ProviderAccount {
        ProviderAccount {
            id: self.id.clone(),
            label: self.label.clone(),
            provider_id: self.provider_id.clone(),
            owner: CredentialOwner::Server,
            enabled: self.enabled,
            credential_id: self.credential_id.clone(),
            allowed_profiles: self.allowed_profiles.clone(),
        }
    }
}
