use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use gatehouse_wire::{CredentialLease, ResolvedEgressBinding, SessionId};
use mochiba_egress_engine::{EgressError, ResolvedSecret, SecretResolver};
use orch_secrets::{CredentialBroker, SessionCredentialScope};

use crate::supervision::unix_timestamp_seconds;

struct CachedSecret {
    value: ResolvedSecret,
    expires_at_unix_seconds: u64,
}

struct SlotEntry {
    credential_id: String,
    lease: Option<CredentialLease>,
    cached: Option<CachedSecret>,
}

/// Tier 1 in-memory zeroized secret resolver with TTL enforcement and instant revocation.
pub(crate) struct Tier1SecretResolver {
    session_id: SessionId,
    broker: Option<Arc<dyn CredentialBroker>>,
    scope: Option<SessionCredentialScope>,
    slots: RwLock<BTreeMap<String, SlotEntry>>,
    revoked_credentials: RwLock<BTreeSet<String>>,
    session_revoked: RwLock<bool>,
}

impl Tier1SecretResolver {
    pub(crate) fn new(
        session_id: SessionId,
        bindings: &[ResolvedEgressBinding],
        broker: Option<Arc<dyn CredentialBroker>>,
        scope: Option<SessionCredentialScope>,
    ) -> Self {
        let mut slots = BTreeMap::new();
        for b in bindings {
            slots.insert(
                b.credential_slot.clone(),
                SlotEntry {
                    credential_id: b.credential_id.clone(),
                    lease: b.lease.clone(),
                    cached: None,
                },
            );
        }
        Self {
            session_id,
            broker,
            scope,
            slots: RwLock::new(slots),
            revoked_credentials: RwLock::new(BTreeSet::new()),
            session_revoked: RwLock::new(false),
        }
    }

    /// Immediately evicts cached zeroized secrets and prevents re-redemption for revoked IDs.
    pub(crate) fn revoke(&self, credential_ids: &[String]) {
        if credential_ids.is_empty() {
            if let Ok(mut flag) = self.session_revoked.write() {
                *flag = true;
            }
            if let Ok(mut slots) = self.slots.write() {
                slots.clear();
            }
            return;
        }
        if let Ok(mut revoked) = self.revoked_credentials.write() {
            for id in credential_ids {
                revoked.insert(id.clone());
            }
        }
        if let Ok(mut slots) = self.slots.write() {
            slots.retain(|_, entry| !credential_ids.contains(&entry.credential_id));
        }
    }

    fn is_revoked(&self, credential_id: &str) -> bool {
        self.session_revoked.read().is_ok_and(|g| *g)
            || self
                .revoked_credentials
                .read()
                .is_ok_and(|set| set.contains(credential_id))
    }
}

#[async_trait]
impl SecretResolver for Tier1SecretResolver {
    async fn resolve(
        &self,
        session_id: SessionId,
        credential_slot: &str,
    ) -> Result<ResolvedSecret, EgressError> {
        if session_id != self.session_id {
            return Err(EgressError::Denied("session_id mismatch".into()));
        }
        if self.session_revoked.read().is_ok_and(|g| *g) {
            return Err(EgressError::SecretUnavailable(
                "session credentials revoked".into(),
            ));
        }
        let now = unix_timestamp_seconds().unwrap_or(0);
        let (credential_id, lease, cached) = {
            let guard = self
                .slots
                .read()
                .map_err(|_| EgressError::SecretUnavailable("slot lock poisoned".into()))?;
            let entry = guard
                .get(credential_slot)
                .ok_or_else(|| EgressError::SecretUnavailable(credential_slot.to_owned()))?;
            let valid_cached = entry
                .cached
                .as_ref()
                .filter(|c| now < c.expires_at_unix_seconds)
                .map(|c| c.value.clone());
            (
                entry.credential_id.clone(),
                entry.lease.clone(),
                valid_cached,
            )
        };
        if self.is_revoked(&credential_id) {
            return Err(EgressError::SecretUnavailable(format!(
                "credential {credential_id} revoked"
            )));
        }
        if let Some(secret) = cached {
            return Ok(secret);
        }
        let lease = lease.ok_or_else(|| {
            EgressError::SecretUnavailable(format!(
                "no Tier 1 lease available for slot {credential_slot}"
            ))
        })?;
        let expires_at = lease.expires_at_unix_seconds;
        if now >= expires_at {
            return Err(EgressError::SecretUnavailable(format!(
                "Tier 1 lease expired for slot {credential_slot}"
            )));
        }
        let broker = self.broker.clone().ok_or_else(|| {
            EgressError::SecretUnavailable("credential broker unavailable".into())
        })?;
        let scope = self
            .scope
            .clone()
            .ok_or_else(|| EgressError::SecretUnavailable("credential scope unavailable".into()))?;
        let redeemed = tokio::task::spawn_blocking(move || broker.redeem(&lease, &scope, now))
            .await
            .map_err(|_| {
                EgressError::SecretUnavailable("credential redemption task failed".into())
            })?
            .map_err(|err| EgressError::SecretUnavailable(err.to_string()))?;
        // Re-check revocation after blocking redemption to eliminate TOCTOU leaks.
        if self.is_revoked(&credential_id) {
            return Err(EgressError::SecretUnavailable(format!(
                "credential {credential_id} revoked during redemption"
            )));
        }
        let resolved = ResolvedSecret::from_string(redeemed.expose_secret().to_owned());
        if let Ok(mut guard) = self.slots.write()
            && let Some(entry) = guard.get_mut(credential_slot)
        {
            if self.is_revoked(&entry.credential_id) {
                return Err(EgressError::SecretUnavailable(format!(
                    "credential {credential_id} revoked"
                )));
            }
            entry.cached = Some(CachedSecret {
                value: resolved.clone(),
                expires_at_unix_seconds: expires_at,
            });
        }
        Ok(resolved)
    }

    async fn revoke_session(&self, session_id: SessionId) {
        if session_id == self.session_id {
            self.revoke(&[]);
        }
    }

    async fn revoke_credentials(&self, session_id: SessionId, credential_ids: &[String]) {
        if session_id == self.session_id {
            self.revoke(credential_ids);
        }
    }
}
