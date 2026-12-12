use gatehouse_wire::{
    CredentialDeliveryMode, CredentialPurpose, DestinationPattern, EgressAction,
    EgressTrafficEvent, InjectionPlacement, ServiceProtocol, SessionId,
};
use mochiba_egress_engine::{EgressError, EgressEventSink, ResolvedSecret, SecretResolver};
use mochiba_state::{Gatehouse, egress::Tier2SessionEntry};
use std::{future::Future, pin::Pin, sync::Arc};

/// In-process Vault secret resolver for Tier 2 Gatehouse egress sessions.
pub(super) struct GatehouseVaultSecretResolver {
    pub(super) server: Gatehouse,
    pub(super) entry: Arc<Tier2SessionEntry>,
}

impl SecretResolver for GatehouseVaultSecretResolver {
    fn resolve<'life0, 'life1, 'async_trait>(
        &'life0 self,
        session_id: SessionId,
        credential_slot: &'life1 str,
    ) -> Pin<Box<dyn Future<Output = Result<ResolvedSecret, EgressError>> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let slot = credential_slot.to_owned();
        Box::pin(async move {
            if session_id != self.entry.session_id || self.entry.cancel.is_cancelled() {
                return Err(EgressError::SecretUnavailable(slot));
            }
            let binding = self
                .entry
                .context
                .bindings
                .iter()
                .find(|b| b.credential_slot == slot)
                .ok_or_else(|| EgressError::SecretUnavailable(slot.clone()))?;
            if self.entry.is_credential_revoked(&binding.credential_id) {
                return Err(EgressError::SecretUnavailable(slot));
            }
            let vault = self
                .server
                .vault()
                .map_err(|_| EgressError::SecretUnavailable(slot.clone()))?;
            let (purpose, recipients) = match binding.delivery {
                CredentialDeliveryMode::SshProxy => {
                    let mut candidates = vec![format!("git-ssh:{slot}")];
                    if let Some(host) = single_git_ssh_host(&self.entry, &slot).await {
                        candidates.push(format!("forge:{host}"));
                    }
                    (CredentialPurpose::GitSshProxy, candidates)
                }
                _ => (
                    CredentialPurpose::EgressInjection,
                    vec![format!("egress:{slot}")],
                ),
            };
            for recipient in recipients {
                if let Ok(secret) = vault
                    .resolve_egress_secret(
                        session_id,
                        self.entry.owner_id,
                        &binding.credential_id,
                        purpose,
                        &recipient,
                    )
                    .await
                {
                    return Ok(ResolvedSecret::from_bytes(secret.as_bytes().to_vec()));
                }
            }
            Err(EgressError::SecretUnavailable(slot))
        })
    }

    fn revoke_credentials<'life0, 'life1, 'async_trait>(
        &'life0 self,
        session_id: SessionId,
        credential_ids: &'life1 [String],
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        let ids = credential_ids.to_vec();
        Box::pin(async move {
            if session_id == self.entry.session_id {
                for id in ids {
                    self.entry.revoke_credential(&id);
                }
            }
        })
    }
}

async fn single_git_ssh_host(entry: &Tier2SessionEntry, slot: &str) -> Option<String> {
    let pol = entry.context.policy.read().await;
    let hosts: Vec<String> = pol
        .policy()
        .rules
        .iter()
        .filter(|r| {
            r.enabled
                && r.matcher.protocol == ServiceProtocol::GitSsh
                && matches!(
                    &r.action,
                    EgressAction::InterceptAndInject { injections }
                    if injections.iter().any(|inj| {
                        inj.credential_slot == slot
                            && matches!(inj.placement, InjectionPlacement::GitSshAgent)
                    })
                )
        })
        .filter_map(|r| match &r.matcher.destination {
            DestinationPattern::Host { name } => Some(name.to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let first = hosts.first()?.clone();
    hosts.iter().all(|h| *h == first).then_some(first)
}

/// Telemetry sink publishing Tier 2 egress traffic events directly into `Gatehouse`.
pub(super) struct StreamHubEventSink {
    pub(super) server: Gatehouse,
}

impl EgressEventSink for StreamHubEventSink {
    fn record<'life0, 'async_trait>(
        &'life0 self,
        event: EgressTrafficEvent,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'async_trait>>
    where
        'life0: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(async move {
            self.server.record_egress_event(event).await;
        })
    }
}
