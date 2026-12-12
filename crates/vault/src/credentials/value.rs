use crate::{CredentialMetadata, VaultError};
use orch_runtime::SecretString;

pub(crate) fn validate_value(
    metadata: &CredentialMetadata,
    secret: &SecretString,
) -> Result<(), VaultError> {
    let value = secret.expose_secret();
    if value.is_empty() || value.len() > 65_536 || value.contains('\0') {
        return Err(VaultError::Invalid("invalid credential value"));
    }
    crate::git::ensure_value(metadata, value)?;
    crate::ssh_key::ensure_git_ssh_proxy_value(metadata, value)?;
    if metadata.ai.as_ref().is_some_and(|binding| {
        matches!(
            binding.kind,
            gatehouse_wire::AiCredentialKind::ApiKey
                | gatehouse_wire::AiCredentialKind::OpenCodeZen
        )
    }) && !value.bytes().all(|byte| byte.is_ascii_graphic())
    {
        return Err(VaultError::Invalid(
            "API key must contain printable ASCII without whitespace",
        ));
    }
    if metadata
        .ai
        .as_ref()
        .is_some_and(|binding| binding.kind == gatehouse_wire::AiCredentialKind::Bedrock)
        || metadata
            .allowed_environment_names
            .iter()
            .any(|name| name == "BEDROCK_CREDENTIALS")
    {
        if !metadata
            .allowed_harnesses
            .contains(&gatehouse_wire::HarnessKind::Claude)
        {
            return Err(VaultError::Invalid(
                "Bedrock credentials require the Claude harness",
            ));
        }
        orch_runtime::BedrockCredential::parse(secret).map_err(|_| {
            VaultError::Invalid(
                "Bedrock credential must be a bearer token or AWS credentials JSON object",
            )
        })?;
    }
    for delivery in &metadata.allowed_deliveries {
        if delivery.purpose == gatehouse_wire::CredentialPurpose::HarnessAuthFile {
            let harness = match delivery.recipient.as_str() {
                "claude" => gatehouse_wire::HarnessKind::Claude,
                "codex" => gatehouse_wire::HarnessKind::Codex,
                _ => return Err(VaultError::Invalid("unsupported native auth recipient")),
            };
            if !metadata.allowed_harnesses.contains(&harness)
                || !metadata
                    .allowed_environment_names
                    .iter()
                    .any(|name| name == "HARNESS_AUTH_FILE")
            {
                return Err(VaultError::Invalid(
                    "native auth requires its harness and fixed delivery binding",
                ));
            }
            orch_runtime::HarnessAuthFile {
                    harness,
                    content: secret.clone(),
                }
                .ensure_valid()
                .map_err(|_| VaultError::Invalid(if harness == gatehouse_wire::HarnessKind::Claude {
                    "Claude auth requires claudeAiOauth.accessToken and scopes including user:inference"
                } else { "invalid native subscription auth JSON" }))?;
        }
    }
    Ok(())
}
