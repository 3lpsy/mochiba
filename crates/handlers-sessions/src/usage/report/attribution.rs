use super::types::BillingMode;
use gatehouse_wire::{ActorId, EnsureValid, SessionId};
use mochiba_providers::{Provider, ProviderAccount, SessionProvider};
use mochiba_state::{Gatehouse, ServerError};
use serde_json::Value;
use std::collections::BTreeMap;

pub(super) struct AccountAttribution {
    pub account_id: Option<String>,
    pub account_label: Option<String>,
    pub provider_id: Option<String>,
    pub billing_mode: BillingMode,
    pub is_retired: bool,
}

/// Resolve session provider attribution, preserving snapshot labels even after retirement.
pub(super) async fn resolve_attribution(
    server: &Gatehouse,
    session_id: &str,
) -> Result<AccountAttribution, ServerError> {
    let Some(doc) = server.store.get("session_providers", session_id).await? else {
        return Ok(AccountAttribution {
            account_id: None,
            account_label: None,
            provider_id: None,
            billing_mode: BillingMode::Unknown,
            is_retired: false,
        });
    };
    let binding: SessionProvider =
        serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
    let account_doc = server
        .store
        .get("provider_accounts", &binding.account_id)
        .await?;
    let account: Option<ProviderAccount> = account_doc
        .map(|doc| serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable))
        .transpose()?;
    let is_credential_active = if let Some(acct) = &account {
        server
            .store
            .get("credentials", &acct.credential_id)
            .await?
            .and_then(|doc| {
                doc.value
                    .pointer("/policy/metadata/is_active")
                    .and_then(Value::as_bool)
            })
            .unwrap_or(false)
    } else {
        false
    };
    let is_retired = account
        .as_ref()
        .is_none_or(|acct| !acct.enabled || !is_credential_active);
    let account_label = account
        .as_ref()
        .map(|acct| acct.label.clone())
        .or(binding.account_label)
        .or_else(|| Some(binding.account_id.clone()));
    let provider_kind = match binding.provider_kind {
        Some(kind) => Some(kind),
        None => server
            .store
            .get("providers", &binding.provider_id)
            .await?
            .map(|doc| serde_json::from_value::<Provider>(doc.value))
            .transpose()
            .map_err(|_| ServerError::Unavailable)?
            .map(|provider| provider.kind),
    };
    Ok(AccountAttribution {
        account_id: Some(binding.account_id),
        account_label,
        provider_id: Some(binding.provider_id),
        billing_mode: BillingMode::from_provider_kind(provider_kind),
        is_retired,
    })
}

pub(super) async fn lookup_username(
    server: &Gatehouse,
    cache: &mut BTreeMap<ActorId, Option<String>>,
    actor_id: ActorId,
) -> Result<Option<String>, ServerError> {
    if let Some(found) = cache.get(&actor_id) {
        return Ok(found.clone());
    }
    let name = server
        .store
        .get("users", &actor_id.to_string())
        .await?
        .and_then(|doc| {
            doc.value
                .get("username")
                .and_then(Value::as_str)
                .map(str::to_owned)
        });
    cache.insert(actor_id, name.clone());
    Ok(name)
}

pub(super) fn parse_actor_filter(raw: Option<&str>) -> Result<Option<ActorId>, ServerError> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let parsed: ActorId = raw.parse().map_err(|_| ServerError::Invalid)?;
    parsed.ensure_valid().map_err(|_| ServerError::Invalid)?;
    Ok(Some(parsed))
}

pub(super) fn is_in_range(ts: u64, since: Option<u64>, until: Option<u64>) -> bool {
    since.is_none_or(|min| ts >= min) && until.is_none_or(|max| ts <= max)
}

pub(super) fn session_created_ms(session_id: SessionId) -> Option<u64> {
    let (secs, nanos) = session_id.as_uuid().get_timestamp()?.to_unix();
    secs.checked_mul(1_000)?
        .checked_add(u64::from(nanos) / 1_000_000)
}
