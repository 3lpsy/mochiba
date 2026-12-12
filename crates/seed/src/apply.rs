use crate::{SeedError, SeedFile, files};
use gatehouse_wire::ActorId;
use mochiba_accounts::{OidcAccounts as _, User};
use mochiba_providers::{ProviderService as _, access};
use mochiba_sessions::SessionPolicy as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use orch_runtime::SecretString;
use serde::Serialize;
use std::path::Path;

/// How many declared records were written and how many already matched.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Outcome {
    pub changed: usize,
    pub unchanged: usize,
}

impl Outcome {
    fn count(&mut self, is_changed: bool) {
        if is_changed {
            self.changed += 1;
        } else {
            self.unchanged += 1;
        }
    }
}

/// Reads the seed file and every file it names before the first write, then applies each record
/// as the bootstrap administrator, in dependency order.
pub async fn apply(
    server: &Gatehouse,
    administrator: ActorId,
    path: &Path,
) -> Result<Outcome, SeedError> {
    let file = SeedFile::read(path)?;
    let subject = file
        .oidc_link
        .as_ref()
        .map(crate::model::OidcLink::subject)
        .transpose()?;
    let values = file
        .credentials
        .iter()
        .map(|credential| {
            files::read_value(&credential.value_file, files::MAX_VALUE_BYTES).map(SecretString::new)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let tokens = file
        .api_tokens
        .iter()
        .map(crate::accounts::read_token)
        .collect::<Result<Vec<_>, _>>()?;
    let admin = administrator_principal(server, administrator).await?;
    let mut outcome = Outcome::default();
    for profile in &file.profiles {
        let id = profile.id.to_string();
        let revision = match stored(server, "profiles", &id, profile).await {
            Stored::Same => {
                outcome.count(false);
                continue;
            }
            Stored::Other(revision) => revision,
        };
        server
            .put_profile(&admin, revision, profile.clone())
            .await
            .map_err(|error| SeedError::record("profile", &id, &error))?;
        outcome.count(true);
    }
    for user in &file.users {
        outcome.count(crate::accounts::ensure_user(server, &admin, user).await?);
    }
    for provider in &file.providers {
        let revision = match stored(server, "providers", &provider.id, provider).await {
            Stored::Same => {
                outcome.count(false);
                continue;
            }
            Stored::Other(revision) => revision,
        };
        server
            .put_provider(&admin, revision, provider.clone())
            .await
            .map_err(|error| {
                SeedError::record("provider", &provider.id, &provider_reason(error))
            })?;
        outcome.count(true);
    }
    for (credential, value) in file.credentials.iter().zip(values) {
        outcome.count(ensure_credential(server, &admin, credential, value).await?);
    }
    for account in &file.accounts {
        let account = account.record();
        let revision = match stored(server, "provider_accounts", &account.id, &account).await {
            Stored::Same => {
                outcome.count(false);
                continue;
            }
            Stored::Other(revision) => revision,
        };
        let id = account.id.clone();
        server
            .put_provider_account(&admin, revision, account)
            .await
            .map_err(|error| SeedError::record("account", &id, &error))?;
        outcome.count(true);
    }
    for (token, secret) in file.api_tokens.iter().zip(&tokens) {
        outcome.count(crate::accounts::ensure_api_token(server, &admin, token, secret).await?);
    }
    if let (Some(link), Some(subject)) = (&file.oidc_link, subject) {
        outcome.count(ensure_link(server, &admin, &link.issuer, &subject).await?);
    }
    Ok(outcome)
}

/// The seed acts with the stored bootstrap account's rights, so a demoted or disabled one stops it.
async fn administrator_principal(
    server: &Gatehouse,
    administrator: ActorId,
) -> Result<Principal, SeedError> {
    let (_, user): (_, User) = server
        .document("users", &administrator.to_string())
        .await
        .map_err(|_| SeedError::Administrator)?;
    if !user.enabled || !user.principal.is_admin {
        return Err(SeedError::Administrator);
    }
    Ok(user.principal)
}

enum Stored {
    Same,
    Other(Option<u64>),
}

/// Compares the stored document with the declared record; an unreadable one is left to the put.
async fn stored<T: Serialize>(server: &Gatehouse, kind: &str, id: &str, declared: &T) -> Stored {
    match server.store.get(kind, id).await {
        Ok(Some(document)) => {
            if serde_json::to_value(declared).is_ok_and(|value| value == document.value) {
                Stored::Same
            } else {
                Stored::Other(Some(document.revision))
            }
        }
        _ => Stored::Other(None),
    }
}

async fn ensure_credential(
    server: &Gatehouse,
    admin: &Principal,
    credential: &crate::model::Credential,
    value: SecretString,
) -> Result<bool, SeedError> {
    let error =
        |error: &dyn std::fmt::Display| SeedError::record("credential", &credential.id, error);
    let vault = server.vault().map_err(|e| error(&e))?;
    let (mut record, mut is_changed) = vault
        .ensure_credential(access(admin), credential.metadata(), value)
        .await
        .map_err(|e| error(&e))?;
    let grants = vault
        .grants(access(admin), &credential.id)
        .await
        .map_err(|e| error(&e))?;
    for grant in &credential.grants {
        if grants.contains(grant) {
            continue;
        }
        record = vault
            .grant(
                access(admin),
                &credential.id,
                grant.clone(),
                record.revision,
            )
            .await
            .map_err(|e| error(&e))?;
        is_changed = true;
    }
    Ok(is_changed)
}

/// An identity already linked to another user is never moved.
async fn ensure_link(
    server: &Gatehouse,
    admin: &Principal,
    issuer: &str,
    subject: &str,
) -> Result<bool, SeedError> {
    let error = |reason: &dyn std::fmt::Display| SeedError::record("oidc_link", issuer, reason);
    match server
        .oidc_link(admin, issuer, subject)
        .await
        .map_err(|e| error(&e))?
    {
        Some(user) if user == admin.actor_id => Ok(false),
        Some(_) => Err(error(&"the identity is already linked to another user")),
        None => {
            server
                .link_oidc(admin, issuer, subject, admin.actor_id)
                .await
                .map_err(|e| error(&e))?;
            Ok(true)
        }
    }
}

fn provider_reason(error: ServerError) -> String {
    match error {
        ServerError::Conflict => "its kind and endpoints are immutable once an account or \
            credential references it; declare another provider"
            .to_owned(),
        error => error.to_string(),
    }
}
