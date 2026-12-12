//! Pure delivery-mode helpers and Vault-compatible defaults for profile secret bindings.

use gatehouse_webui_api::{CredentialRecord, Profile};
use gatehouse_wire::{
    CredentialDeliveryMode, CredentialPurpose, PlaceholderFormat, ProfileSecretBinding,
    is_valid_credential_slot,
};

use super::kind::{derive_slot_slug, strip_slot_prefix};

/// Returns `(egress_injected, ssh_proxy, direct_env)` delivery capabilities for a credential.
pub(super) fn allowed_delivery_modes(record: &CredentialRecord) -> (bool, bool, bool) {
    let metadata = &record.metadata;
    let has_egress = metadata
        .allowed_deliveries
        .iter()
        .any(|d| d.purpose == CredentialPurpose::EgressInjection);
    let has_ssh = metadata
        .allowed_deliveries
        .iter()
        .any(|d| d.purpose == CredentialPurpose::GitSshProxy);
    let has_env = !metadata.allowed_environment_names.is_empty()
        && metadata.allowed_deliveries.iter().any(|d| {
            d.purpose == CredentialPurpose::HarnessEnvironment && d.recipient == "harness"
        })
        && !metadata
            .allowed_deliveries
            .iter()
            .any(|d| d.purpose == CredentialPurpose::HarnessAuthFile || d.recipient == "provider");
    (has_egress, has_ssh, has_env)
}

pub(super) fn is_available(record: &CredentialRecord, profile: &Profile) -> bool {
    let metadata = &record.metadata;
    if metadata.ai.is_none()
        && metadata.is_active
        && metadata.allowed_profiles.contains(&profile.id)
    {
        let (has_egress, has_ssh, has_env) = allowed_delivery_modes(record);
        let harness_ok = has_ssh
            || metadata.allowed_harnesses.is_empty()
            || metadata
                .allowed_harnesses
                .iter()
                .any(|harness| profile.harnesses.contains(harness));
        return harness_ok && (has_egress || has_ssh || has_env);
    }
    false
}

/// Extracts the default valid credential slot for an `EgressInjection` delivery.
pub(super) fn default_egress_slot(record: &CredentialRecord) -> String {
    let metadata = &record.metadata;
    if let Some(delivery) = metadata
        .allowed_deliveries
        .iter()
        .find(|d| d.purpose == CredentialPurpose::EgressInjection)
    {
        let bare = strip_slot_prefix(&delivery.recipient);
        if bare != "*" && is_valid_credential_slot(bare) {
            return bare.to_owned();
        }
    }
    let env_hint = metadata
        .allowed_environment_names
        .first()
        .filter(|name| name.as_str() != "EGRESS_SLOT_SECRET")
        .map_or(metadata.label.as_str(), String::as_str);
    derive_slot_slug(env_hint, "secret_slot")
}

/// Extracts the default valid credential slot for a `GitSshProxy` delivery.
pub(super) fn default_ssh_slot(record: &CredentialRecord) -> String {
    let metadata = &record.metadata;
    if let Some(delivery) = metadata
        .allowed_deliveries
        .iter()
        .find(|d| d.purpose == CredentialPurpose::GitSshProxy)
    {
        if let Some(host) = delivery.recipient.strip_prefix("forge:") {
            return derive_slot_slug(host, "git_ssh");
        }
        let bare = strip_slot_prefix(&delivery.recipient);
        if is_valid_credential_slot(bare) {
            return bare.to_owned();
        }
    }
    derive_slot_slug(&metadata.label, "git_ssh")
}

/// Computes the safe default binding for a newly attached profile secret.
pub(super) fn default_binding_for_record(
    record: &CredentialRecord,
    profile: &Profile,
) -> ProfileSecretBinding {
    let metadata = &record.metadata;
    let (has_egress, has_ssh, has_env) = allowed_delivery_modes(record);
    let harnesses = if metadata.allowed_harnesses.is_empty() {
        profile.harnesses.clone()
    } else {
        profile
            .harnesses
            .iter()
            .filter(|h| metadata.allowed_harnesses.contains(h))
            .copied()
            .collect()
    };
    if has_ssh {
        return ProfileSecretBinding {
            credential_id: metadata.id.clone(),
            environment_name: String::new(),
            harnesses,
            delivery: CredentialDeliveryMode::SshProxy,
            credential_slot: Some(default_ssh_slot(record)),
        };
    }
    if has_egress {
        let env_name = metadata
            .allowed_environment_names
            .first()
            .filter(|name| name.as_str() != "EGRESS_SLOT_SECRET")
            .cloned()
            .unwrap_or_default();
        return ProfileSecretBinding {
            credential_id: metadata.id.clone(),
            environment_name: env_name,
            harnesses,
            delivery: CredentialDeliveryMode::EgressInjected {
                placeholder_format: PlaceholderFormat::Opaque,
            },
            credential_slot: Some(default_egress_slot(record)),
        };
    }
    let env_name = if has_env {
        metadata
            .allowed_environment_names
            .first()
            .cloned()
            .unwrap_or_default()
    } else {
        String::new()
    };
    ProfileSecretBinding {
        credential_id: metadata.id.clone(),
        environment_name: env_name,
        harnesses,
        delivery: CredentialDeliveryMode::DirectEnv,
        credential_slot: None,
    }
}

/// Normalizes `environment_name` and `credential_slot` when switching a binding's delivery mode.
pub(super) fn transition_binding_mode(
    binding: &mut ProfileSecretBinding,
    record: &CredentialRecord,
    mode_id: &str,
) {
    match mode_id {
        "ssh_proxy" => {
            binding.delivery = CredentialDeliveryMode::SshProxy;
            binding.environment_name.clear();
            if binding
                .credential_slot
                .as_deref()
                .is_none_or(|s| !is_valid_credential_slot(s))
            {
                binding.credential_slot = Some(default_ssh_slot(record));
            }
        }
        "direct_env" => {
            binding.delivery = CredentialDeliveryMode::DirectEnv;
            binding.credential_slot = None;
            let allowed = &record.metadata.allowed_environment_names;
            if !allowed.is_empty()
                && (binding.environment_name.is_empty()
                    || !allowed.contains(&binding.environment_name))
            {
                binding.environment_name.clone_from(&allowed[0]);
            }
        }
        _ => {
            binding.delivery = CredentialDeliveryMode::EgressInjected {
                placeholder_format: PlaceholderFormat::Opaque,
            };
            if binding
                .credential_slot
                .as_deref()
                .is_none_or(|s| !is_valid_credential_slot(s))
            {
                binding.credential_slot = Some(default_egress_slot(record));
            }
        }
    }
}

pub(super) fn delivery_mode_id(mode: CredentialDeliveryMode) -> &'static str {
    match mode {
        CredentialDeliveryMode::EgressInjected { .. } => "egress_injected",
        CredentialDeliveryMode::SshProxy => "ssh_proxy",
        CredentialDeliveryMode::DirectEnv | CredentialDeliveryMode::DirectAuthFile => "direct_env",
    }
}
