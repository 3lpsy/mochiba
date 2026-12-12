use std::{collections::BTreeSet, future::Future};

use gatehouse_wire::{
    CredentialDeliveryMode, CredentialPurpose, EnsureValid, HarnessKind, ProfileSecretBinding,
    SessionId,
};

use mochiba_state::{Gatehouse, Principal, Profile, ServerError};

pub trait SessionSecrets {
    fn ensure_profile_secrets(
        &self,
        actor: &Principal,
        profile: &Profile,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn profile_secret_requests(
        &self,
        actor: &Principal,
        profile: &Profile,
        harness: HarnessKind,
        session_id: SessionId,
    ) -> impl Future<Output = Result<Vec<gatehouse_vault::LeaseRequest>, ServerError>> + Send;
}

impl SessionSecrets for Gatehouse {
    async fn ensure_profile_secrets(
        &self,
        actor: &Principal,
        profile: &Profile,
    ) -> Result<(), ServerError> {
        if profile.secret_bindings.len() > 31 {
            return Err(ServerError::Invalid);
        }
        let mut env_destinations = BTreeSet::new();
        let mut slot_destinations = BTreeSet::new();
        for binding in &profile.secret_bindings {
            binding.ensure_valid().map_err(|_| ServerError::Invalid)?;
            if !binding.harnesses.is_subset(&profile.harnesses) {
                return Err(ServerError::Invalid);
            }
            for harness in &binding.harnesses {
                if !binding.environment_name.is_empty()
                    && !env_destinations.insert((*harness, binding.environment_name.clone()))
                {
                    return Err(ServerError::Invalid);
                }
                if let Some(slot) = &binding.credential_slot
                    && !slot_destinations.insert((*harness, slot.clone()))
                {
                    return Err(ServerError::Invalid);
                }
                ensure_secret_binding(self, actor, profile, binding, *harness).await?;
            }
        }
        Ok(())
    }
    async fn profile_secret_requests(
        &self,
        actor: &Principal,
        profile: &Profile,
        harness: HarnessKind,
        session_id: SessionId,
    ) -> Result<Vec<gatehouse_vault::LeaseRequest>, ServerError> {
        let mut requests = Vec::new();
        for binding in profile
            .secret_bindings
            .iter()
            .filter(|binding| binding.harnesses.contains(&harness))
        {
            // Older profiles may bind names that the worker now reserves for an AI account.
            binding.ensure_valid().map_err(|_| ServerError::Invalid)?;
            ensure_secret_binding(self, actor, profile, binding, harness).await?;
            // Credentialless EgressInjected/SshProxy bindings resolve post-machine placement.
            if matches!(
                binding.delivery,
                CredentialDeliveryMode::EgressInjected { .. } | CredentialDeliveryMode::SshProxy
            ) {
                continue;
            }
            requests.push(gatehouse_vault::LeaseRequest {
                credential_id: binding.credential_id.clone(),
                session_id,
                environment_name: binding.environment_name.clone(),
                purpose: CredentialPurpose::HarnessEnvironment,
                recipient: "harness".into(),
                ttl_seconds: 300,
            });
        }
        Ok(requests)
    }
}

async fn ensure_secret_binding(
    server: &Gatehouse,
    actor: &Principal,
    profile: &Profile,
    binding: &ProfileSecretBinding,
    harness: HarnessKind,
) -> Result<(), ServerError> {
    let record = server
        .vault()?
        .get(
            gatehouse_vault::Access {
                actor_id: actor.actor_id,
                is_admin: actor.is_admin,
            },
            &binding.credential_id,
        )
        .await?;
    let metadata = record.metadata;
    if metadata.ai.is_some()
        || !metadata.is_active
        || !metadata.allowed_profiles.contains(&profile.id)
        || !metadata.allowed_harnesses.contains(&harness)
        || metadata.allowed_deliveries.iter().any(|delivery| {
            delivery.purpose == CredentialPurpose::HarnessAuthFile
                || delivery.recipient == "provider"
        })
    {
        return Err(ServerError::Forbidden);
    }
    match binding.delivery {
        CredentialDeliveryMode::DirectEnv | CredentialDeliveryMode::DirectAuthFile => {
            if !metadata
                .allowed_environment_names
                .contains(&binding.environment_name)
                || !metadata.allowed_deliveries.iter().any(|delivery| {
                    delivery.purpose == CredentialPurpose::HarnessEnvironment
                        && delivery.recipient == "harness"
                })
            {
                return Err(ServerError::Forbidden);
            }
        }
        CredentialDeliveryMode::EgressInjected { .. } => {
            let slot = binding
                .credential_slot
                .as_deref()
                .ok_or(ServerError::Invalid)?;
            let expected = format!("egress:{slot}");
            let allowed = metadata.allowed_deliveries.iter().any(|delivery| {
                delivery.purpose == CredentialPurpose::EgressInjection
                    && (delivery.recipient == expected || delivery.recipient == "egress:*")
            });
            if !allowed {
                return Err(ServerError::Forbidden);
            }
            if !binding.environment_name.is_empty()
                && !metadata.allowed_environment_names.is_empty()
                && !metadata
                    .allowed_environment_names
                    .contains(&binding.environment_name)
            {
                return Err(ServerError::Forbidden);
            }
        }
        CredentialDeliveryMode::SshProxy => {
            let slot = binding
                .credential_slot
                .as_deref()
                .ok_or(ServerError::Invalid)?;
            let expected = format!("git-ssh:{slot}");
            let allowed = metadata.allowed_deliveries.iter().any(|delivery| {
                delivery.purpose == CredentialPurpose::GitSshProxy
                    && (delivery.recipient == expected
                        || delivery
                            .recipient
                            .strip_prefix("forge:")
                            .is_some_and(|h| !h.is_empty() && !h.contains([' ', '/', ':'])))
            });
            if !allowed {
                return Err(ServerError::Forbidden);
            }
        }
    }
    Ok(())
}

pub(super) async fn session_leases(
    server: &Gatehouse,
    actor: &Principal,
    requests: Vec<gatehouse_vault::LeaseRequest>,
) -> Result<Vec<gatehouse_wire::CredentialLease>, ServerError> {
    let mut leases = Vec::new();
    for request in requests {
        leases.push(
            server
                .vault()?
                .lease(
                    gatehouse_vault::Access {
                        actor_id: actor.actor_id,
                        is_admin: actor.is_admin,
                    },
                    request,
                )
                .await?,
        );
    }
    Ok(leases)
}
