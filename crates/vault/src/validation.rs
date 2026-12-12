use crate::{CredentialMetadata, Delivery, Team, UseGrant, VaultError};
use gatehouse_wire::{
    CredentialOwner, CredentialPurpose, CredentialSubject, EnsureValid, GitCredentialKind,
    is_valid_credential_slot,
};

pub(crate) fn ensure_id(value: &str) -> Result<(), VaultError> {
    if !gatehouse_store::is_record_name(value) {
        return Err(VaultError::Invalid("invalid identifier"));
    }
    Ok(())
}

impl CredentialMetadata {
    pub fn ensure_valid(&self) -> Result<(), VaultError> {
        ensure_id(&self.id)?;
        if let Some(git) = &self.git {
            git.ensure_valid().map_err(VaultError::Invalid)?;
            let recipient = gatehouse_wire::git_credential_recipient(&git.repository)
                .map_err(VaultError::Invalid)?;
            let has_ssh_proxy = self
                .allowed_deliveries
                .iter()
                .any(|d| d.purpose == CredentialPurpose::GitSshProxy);
            if has_ssh_proxy {
                let env_ok = self.allowed_environment_names.is_empty()
                    || self
                        .allowed_environment_names
                        .iter()
                        .all(|n| n == "GIT_AUTH" || n == "GIT_SSH_PROXY");
                let deliveries_ok = self.allowed_deliveries.iter().all(|d| {
                    d.purpose == CredentialPurpose::GitSshProxy
                        || (d.purpose == CredentialPurpose::AssetFetch && d.recipient == recipient)
                });
                if self.ai.is_some()
                    || git.kind != GitCredentialKind::SshKey
                    || self.allowed_profiles.is_empty()
                    || !env_ok
                    || !deliveries_ok
                {
                    return Err(VaultError::Invalid(
                        "Git SSH proxy secrets require an SSH key, profile scope, and valid deliveries",
                    ));
                }
            } else if self.ai.is_some()
                || self.allowed_profiles.is_empty()
                || !self.allowed_harnesses.is_empty()
                || self.allowed_environment_names != ["GIT_AUTH"]
                || self.allowed_deliveries.len() != 1
                || self.allowed_deliveries[0].purpose != CredentialPurpose::AssetFetch
                || self.allowed_deliveries[0].recipient != recipient
            {
                return Err(VaultError::Invalid(
                    "Git secrets require an exact repository service binding and profile scope",
                ));
            }
        }
        if let Some(ai) = &self.ai {
            ensure_id(&ai.provider_id)?;
        }
        if self.label.trim().is_empty() || self.label.len() > 256 || self.label.contains('\0') {
            return Err(VaultError::Invalid("invalid label"));
        }
        if let CredentialOwner::User(actor) = self.owner {
            actor
                .ensure_valid()
                .map_err(|_| VaultError::Invalid("invalid owner"))?;
        }
        if self.allowed_profiles.len() > 64
            || self.allowed_harnesses.len() > 16
            || self.allowed_environment_names.len() > 64
            || self.allowed_deliveries.len() > 64
        {
            return Err(VaultError::Invalid("credential policy capacity"));
        }
        for profile in &self.allowed_profiles {
            profile
                .ensure_valid()
                .map_err(|_| VaultError::Invalid("invalid profile"))?;
        }
        for name in &self.allowed_environment_names {
            let mut bytes = name.bytes();
            if name.len() > 256
                || !bytes
                    .next()
                    .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
            {
                return Err(VaultError::Invalid("invalid environment name"));
            }
        }
        for delivery in &self.allowed_deliveries {
            ensure_delivery(self, delivery)?;
        }
        Ok(())
    }
}

fn ensure_delivery(metadata: &CredentialMetadata, delivery: &Delivery) -> Result<(), VaultError> {
    if matches!(
        delivery.purpose,
        CredentialPurpose::GitHosting | CredentialPurpose::Notification
    ) && (!metadata.allowed_harnesses.is_empty() || metadata.ai.is_some())
    {
        return Err(VaultError::Invalid(
            "server-only credentials cannot allow harnesses or AI bindings",
        ));
    }
    match delivery.purpose {
        CredentialPurpose::EgressInjection => {
            let valid = delivery.recipient == "egress:*"
                || delivery
                    .recipient
                    .strip_prefix("egress:")
                    .is_some_and(is_valid_credential_slot);
            if !valid {
                return Err(VaultError::Invalid(
                    "egress injection recipient must be egress:<slot> or egress:*",
                ));
            }
            return Ok(());
        }
        CredentialPurpose::GitSshProxy => {
            let valid = delivery
                .recipient
                .strip_prefix("git-ssh:")
                .is_some_and(is_valid_credential_slot)
                || delivery
                    .recipient
                    .strip_prefix("forge:")
                    .is_some_and(is_valid_forge_host);
            if !valid {
                return Err(VaultError::Invalid(
                    "Git SSH proxy recipient must be git-ssh:<slot> or forge:<host>",
                ));
            }
            return Ok(());
        }
        _ => {}
    }
    if delivery.recipient.is_empty()
        || delivery.recipient.len() > 512
        || !delivery
            .recipient
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_.:-/".contains(&byte))
    {
        return Err(VaultError::Invalid("invalid recipient"));
    }
    Ok(())
}

fn is_valid_forge_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 253
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}
impl Team {
    pub fn ensure_valid(&self) -> Result<(), VaultError> {
        ensure_id(&self.id)?;
        if self.name.trim().is_empty()
            || self.name.len() > 256
            || self.name.contains('\0')
            || self.members.len() > 1000
        {
            return Err(VaultError::Invalid("invalid team"));
        }
        for member in &self.members {
            member
                .ensure_valid()
                .map_err(|_| VaultError::Invalid("invalid member"))?;
        }
        Ok(())
    }
}
impl UseGrant {
    pub fn ensure_valid(&self) -> Result<(), VaultError> {
        match &self.subject {
            CredentialSubject::User(user) => user
                .ensure_valid()
                .map_err(|_| VaultError::Invalid("invalid user"))?,
            CredentialSubject::Team(team) => ensure_id(team)?,
        }
        if self.expires_at_unix_seconds == Some(0) {
            return Err(VaultError::Invalid("invalid grant expiry"));
        }
        Ok(())
    }
}
