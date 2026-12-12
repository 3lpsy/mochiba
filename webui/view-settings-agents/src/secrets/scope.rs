use std::collections::BTreeSet;

use gatehouse_webui_api::{CredentialMetadata, CredentialRecord, Delivery, Principal};
use gatehouse_wire::{
    CredentialOwner, CredentialPurpose, GitCredentialKind, HarnessKind, ProfileId, RequestId,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum McpBindingMode {
    StdioEnv,
    HttpHeader,
}

pub(super) use super::kind::SecretKind;
use super::kind::{normalize_git_hosting_recipient, normalize_slot_recipient, strip_slot_prefix};

#[derive(Clone, PartialEq)]
pub(super) struct SecretDraft {
    pub id: String,
    pub label: String,
    pub kind: SecretKind,
    pub environment: String,
    pub recipient: String,
    pub egress_slot: String,
    pub mcp_server_id: String,
    pub mcp_binding_mode: McpBindingMode,
    pub mcp_header_name: String,
    pub git_kind: GitCredentialKind,
    pub repository: String,
    pub git_ssh_proxy_enabled: bool,
    pub git_ssh_slot: String,
    pub profiles: BTreeSet<ProfileId>,
    pub harnesses: BTreeSet<HarnessKind>,
    pub server_owned: bool,
}

impl SecretDraft {
    pub(super) fn new(existing: Option<&CredentialRecord>) -> Self {
        let mut draft = Self {
            id: RequestId::new().to_string(),
            label: String::new(),
            kind: SecretKind::EgressProxy,
            environment: String::new(),
            recipient: String::new(),
            egress_slot: String::new(),
            mcp_server_id: String::new(),
            mcp_binding_mode: McpBindingMode::StdioEnv,
            mcp_header_name: String::new(),
            git_kind: GitCredentialKind::HttpsToken,
            repository: String::new(),
            git_ssh_proxy_enabled: false,
            git_ssh_slot: String::new(),
            profiles: BTreeSet::new(),
            harnesses: [
                HarnessKind::Claude,
                HarnessKind::Codex,
                HarnessKind::OpenCode,
            ]
            .into(),
            server_owned: false,
        };
        if let Some(record) = existing {
            let metadata = &record.metadata;
            draft.id.clone_from(&metadata.id);
            draft.label.clone_from(&metadata.label);
            draft.profiles = metadata.allowed_profiles.iter().copied().collect();
            draft.harnesses = metadata.allowed_harnesses.iter().copied().collect();
            draft.server_owned = metadata.owner == CredentialOwner::Server;
            if let Some(delivery) = metadata.allowed_deliveries.first() {
                draft.kind = SecretKind::ALL
                    .iter()
                    .find(|(kind, _)| {
                        *kind != SecretKind::Git && kind.purpose() == delivery.purpose
                    })
                    .map_or(SecretKind::Environment, |(kind, _)| *kind);
                draft.recipient.clone_from(&delivery.recipient);
            }
            draft.environment = metadata
                .allowed_environment_names
                .first()
                .cloned()
                .unwrap_or_default();
            if draft.kind == SecretKind::EgressProxy {
                draft.egress_slot = strip_slot_prefix(&draft.recipient).to_owned();
                if draft.environment == SecretKind::EgressProxy.reference_name() {
                    draft.environment.clear();
                }
            }
            if draft.kind == SecretKind::McpServer {
                draft.mcp_server_id = draft
                    .recipient
                    .strip_prefix("mcp:")
                    .unwrap_or(&draft.recipient)
                    .to_owned();
                if let Some(suffix) = draft.environment.strip_prefix("MCP_HEADER_") {
                    draft.mcp_binding_mode = McpBindingMode::HttpHeader;
                    draft.mcp_header_name = suffix.replace('_', "-");
                }
            }
            if let Some(ssh_delivery) = metadata
                .allowed_deliveries
                .iter()
                .find(|d| d.purpose == CredentialPurpose::GitSshProxy)
            {
                draft.git_ssh_proxy_enabled = true;
                strip_slot_prefix(&ssh_delivery.recipient).clone_into(&mut draft.git_ssh_slot);
            }
        }
        if let Some(git) = existing.and_then(|record| record.metadata.git.as_ref()) {
            draft.kind = SecretKind::Git;
            draft.repository.clone_from(&git.repository);
            draft.git_kind = git.kind;
        }
        draft
    }

    fn resolve_egress_delivery(&self) -> Result<(String, Vec<Delivery>), String> {
        let recipient =
            normalize_slot_recipient(&self.egress_slot, CredentialPurpose::EgressInjection)?;
        let env_name = self.environment.trim().to_owned();
        let env = if env_name.is_empty() {
            self.kind.reference_name().to_owned()
        } else {
            let slot_for_validation = match strip_slot_prefix(&recipient) {
                "*" => "egress_slot".to_owned(),
                slot => slot.to_owned(),
            };
            gatehouse_wire::EnsureValid::ensure_valid(&gatehouse_wire::ProfileSecretBinding {
                credential_id: self.id.clone(),
                environment_name: env_name.clone(),
                harnesses: self.harnesses.clone(),
                delivery: gatehouse_wire::CredentialDeliveryMode::EgressInjected {
                    placeholder_format: gatehouse_wire::PlaceholderFormat::Opaque,
                },
                credential_slot: Some(slot_for_validation),
            })
            .map_err(|err| err.to_string())?;
            env_name
        };
        Ok((
            env,
            vec![Delivery {
                purpose: CredentialPurpose::EgressInjection,
                recipient,
            }],
        ))
    }

    fn resolve_deliveries(
        &self,
    ) -> Result<
        (
            String,
            Vec<Delivery>,
            Option<gatehouse_wire::GitCredentialBinding>,
        ),
        String,
    > {
        match self.kind {
            SecretKind::EgressProxy => {
                let (env, deliveries) = self.resolve_egress_delivery()?;
                Ok((env, deliveries, None))
            }
            SecretKind::Git => {
                let binding = gatehouse_wire::GitCredentialBinding {
                    repository: gatehouse_wire::canonical_git_repository(self.repository.trim())
                        .map_err(str::to_owned)?,
                    kind: self.git_kind,
                };
                binding.ensure_valid().map_err(str::to_owned)?;
                let recipient = gatehouse_wire::git_credential_recipient(&binding.repository)
                    .map_err(str::to_owned)?;
                let mut deliveries = vec![Delivery {
                    purpose: self.kind.purpose(),
                    recipient,
                }];
                if self.git_kind == GitCredentialKind::SshKey && self.git_ssh_proxy_enabled {
                    let slot_recipient = normalize_slot_recipient(
                        &self.git_ssh_slot,
                        CredentialPurpose::GitSshProxy,
                    )?;
                    deliveries.push(Delivery {
                        purpose: CredentialPurpose::GitSshProxy,
                        recipient: slot_recipient,
                    });
                }
                Ok((self.kind.reference_name().into(), deliveries, Some(binding)))
            }
            SecretKind::Environment => {
                let env = self.environment.trim().to_owned();
                gatehouse_wire::EnsureValid::ensure_valid(&gatehouse_wire::ProfileSecretBinding {
                    credential_id: self.id.clone(),
                    environment_name: env.clone(),
                    harnesses: self.harnesses.clone(),
                    delivery: gatehouse_wire::CredentialDeliveryMode::default(),
                    credential_slot: None,
                })
                .map_err(|error| error.to_string())?;
                Ok((
                    env,
                    vec![Delivery {
                        purpose: self.kind.purpose(),
                        recipient: "harness".into(),
                    }],
                    None,
                ))
            }
            SecretKind::McpServer => {
                let (env, recipient) = super::mcp_fields::resolve_mcp_delivery(self)?;
                Ok((
                    env,
                    vec![Delivery {
                        purpose: self.kind.purpose(),
                        recipient,
                    }],
                    None,
                ))
            }
            SecretKind::GitHosting => Ok((
                self.kind.reference_name().into(),
                vec![Delivery {
                    purpose: self.kind.purpose(),
                    recipient: normalize_git_hosting_recipient(&self.recipient)?,
                }],
                None,
            )),
            _ => Ok((
                self.kind.reference_name().into(),
                vec![Delivery {
                    purpose: self.kind.purpose(),
                    recipient: self.recipient.trim().to_owned(),
                }],
                None,
            )),
        }
    }

    pub(super) fn metadata(
        &self,
        principal: &Principal,
        existing: Option<&CredentialRecord>,
    ) -> Result<CredentialMetadata, String> {
        if self.label.trim().is_empty()
            || (self.kind.is_profile_scoped() && self.profiles.is_empty())
            || (self.kind.is_harness_scoped() && self.harnesses.is_empty())
        {
            return Err(match self.kind {
                SecretKind::Notification => "Enter a secret name.".into(),
                SecretKind::Git | SecretKind::GitHosting => {
                    "Enter a name and choose allowed profiles.".into()
                }
                _ => "Enter a name and choose allowed profiles and harnesses.".into(),
            });
        }
        let (environment, deliveries, git) = self.resolve_deliveries()?;
        if environment.is_empty() || deliveries.iter().any(|d| d.recipient.is_empty()) {
            return Err("Complete the delivery fields.".into());
        }
        let mut metadata = CredentialMetadata {
            git,
            ai: None,
            id: self.id.clone(),
            label: self.label.clone(),
            owner: if self.server_owned && principal.is_admin {
                CredentialOwner::Server
            } else {
                CredentialOwner::User(principal.actor_id)
            },
            is_active: existing.is_none_or(|record| record.metadata.is_active),
            allowed_profiles: if self.kind.is_profile_scoped() {
                self.profiles.iter().copied().collect()
            } else {
                vec![]
            },
            allowed_harnesses: if self.kind.is_harness_scoped() {
                self.harnesses.iter().copied().collect()
            } else {
                vec![]
            },
            allowed_environment_names: vec![environment],
            allowed_deliveries: deliveries,
        };
        if let Some(record) = existing {
            metadata.owner = record.metadata.owner.clone();
            if self.kind == SecretKind::Git {
                return Ok(metadata);
            }
            let primary_delivery = metadata.allowed_deliveries[0].clone();
            let primary_env = metadata.allowed_environment_names[0].clone();
            metadata
                .allowed_deliveries
                .clone_from(&record.metadata.allowed_deliveries);
            metadata
                .allowed_environment_names
                .clone_from(&record.metadata.allowed_environment_names);
            if let Some(first) = metadata.allowed_deliveries.first_mut() {
                *first = primary_delivery;
            } else {
                metadata.allowed_deliveries.push(primary_delivery);
            }
            if let Some(first) = metadata.allowed_environment_names.first_mut() {
                *first = primary_env;
            } else {
                metadata.allowed_environment_names.push(primary_env);
            }
        }
        Ok(metadata)
    }
}
