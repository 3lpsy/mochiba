use crate::ServerError;
use gatehouse_wire::{ActorId, EgressRule, SessionId};
use mochiba_egress_engine::EgressSessionContext;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, RwLock},
};
use tokio_util::sync::CancellationToken;

/// Active Tier 2 Gatehouse egress session context and instant-revocation state.
pub struct Tier2SessionEntry {
    pub session_id: SessionId,
    pub owner_id: ActorId,
    pub machine_id: String,
    pub context: Arc<EgressSessionContext>,
    pub cancel: CancellationToken,
    revoked_credentials: RwLock<BTreeSet<String>>,
}

impl Tier2SessionEntry {
    pub fn revoke_credential(&self, credential_id: &str) {
        self.revoked_credentials
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(credential_id.to_owned());
    }

    pub fn is_credential_revoked(&self, credential_id: &str) -> bool {
        self.revoked_credentials
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains(credential_id)
    }

    pub fn is_using_credential(&self, credential_id: &str) -> bool {
        self.context
            .bindings
            .iter()
            .any(|b| b.credential_id == credential_id)
    }
}

/// Registry of active Tier 2 Gatehouse-hosted egress sessions.
#[derive(Default)]
pub struct GatehouseEgressRegistry {
    entries: RwLock<BTreeMap<SessionId, Arc<Tier2SessionEntry>>>,
}

impl GatehouseEgressRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(
        &self,
        owner_id: ActorId,
        machine_id: String,
        context: Arc<EgressSessionContext>,
    ) -> Arc<Tier2SessionEntry> {
        let session_id = context.session_id;
        let entry = Arc::new(Tier2SessionEntry {
            session_id,
            owner_id,
            machine_id,
            context,
            cancel: CancellationToken::new(),
            revoked_credentials: RwLock::new(BTreeSet::new()),
        });
        let previous = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(session_id, Arc::clone(&entry));
        if let Some(old) = previous {
            old.cancel.cancel();
        }
        entry
    }

    #[allow(clippy::too_many_arguments)]
    pub fn register_session(
        &self,
        owner_id: ActorId,
        machine_id: String,
        session_id: SessionId,
        policy: mochiba_egress_engine::CompiledEgressPolicy,
        bindings: Vec<gatehouse_wire::ResolvedEgressBinding>,
        session_ca: Option<Arc<mochiba_egress_engine::SessionCaBundle>>,
        upstream_ca_pems: Vec<String>,
        prompt_timeout_seconds: u32,
        policy_label: Option<String>,
    ) -> Arc<Tier2SessionEntry> {
        let context = Arc::new(EgressSessionContext {
            session_id,
            policy: Arc::new(tokio::sync::RwLock::new(policy)),
            bindings,
            session_ca,
            placement: gatehouse_wire::EgressPlacement::Gatehouse,
            upstream_ca_pems,
            prompt_timeout_seconds,
            policy_label,
        });
        self.register(owner_id, machine_id, context)
    }

    pub fn get(&self, session_id: SessionId) -> Option<Arc<Tier2SessionEntry>> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&session_id)
            .cloned()
    }

    pub fn get_for_machine(
        &self,
        session_id: SessionId,
        machine_id: &str,
    ) -> Option<Arc<Tier2SessionEntry>> {
        let entry = self.get(session_id)?;
        (entry.machine_id == machine_id).then_some(entry)
    }

    pub fn remove(&self, session_id: SessionId) -> bool {
        let removed = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&session_id);
        if let Some(entry) = removed {
            entry.cancel.cancel();
            true
        } else {
            false
        }
    }

    /// Applies a live rule delta to an active Tier 2 session; returns false if not Tier 2.
    pub async fn apply_rule_delta(
        &self,
        session_id: SessionId,
        rule: EgressRule,
    ) -> Result<bool, ServerError> {
        let Some(entry) = self.get(session_id) else {
            return Ok(false);
        };
        let mut policy = entry.context.policy.write().await;
        policy
            .add_session_rule(rule)
            .map_err(|_| ServerError::Invalid)?;
        Ok(true)
    }

    /// Returns active Tier 2 session entries referencing `credential_id`.
    pub fn entries_using_credential(&self, credential_id: &str) -> Vec<Arc<Tier2SessionEntry>> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .filter(|entry| entry.is_using_credential(credential_id))
            .cloned()
            .collect()
    }

    /// Returns all active Tier 2 session entries.
    pub fn all_entries(&self) -> Vec<Arc<Tier2SessionEntry>> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .values()
            .cloned()
            .collect()
    }

    /// Immediately marks a credential revoked in every active Tier 2 session referencing it.
    pub fn revoke_credential(&self, credential_id: &str) -> Vec<(SessionId, String)> {
        let entries = self
            .entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut affected = Vec::new();
        for entry in entries.values() {
            if entry.is_using_credential(credential_id) {
                entry.revoke_credential(credential_id);
                affected.push((entry.session_id, entry.machine_id.clone()));
            }
        }
        affected
    }

    pub fn is_credential_revoked(&self, session_id: SessionId, credential_id: &str) -> bool {
        self.get(session_id)
            .is_some_and(|entry| entry.is_credential_revoked(credential_id))
    }

    pub fn active_count(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }
}
