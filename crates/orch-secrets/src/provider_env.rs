use gatehouse_wire::{CredentialLease, CredentialPurpose, HarnessKind};
use orch_runtime::{BedrockCredential, EnvironmentVariables, HarnessAuthFile, SecretString};

use crate::SecretError;

pub(crate) const BEDROCK_ENV_BINDING: &str = "BEDROCK_CREDENTIALS";

pub(crate) fn is_bedrock_lease(lease: &CredentialLease) -> bool {
    lease.purpose == CredentialPurpose::HarnessEnvironment
        && lease.environment_name == BEDROCK_ENV_BINDING
}

pub(crate) fn apply_bedrock_lease(
    lease: &CredentialLease,
    value: &SecretString,
    environment: &mut EnvironmentVariables,
) -> Result<(), SecretError> {
    if lease.recipient != "provider" || lease.harness != HarnessKind::Claude {
        return Err(SecretError::Denied);
    }
    let has_use_bedrock = environment
        .iter()
        .any(|(name, val)| name == "CLAUDE_CODE_USE_BEDROCK" && val.expose() == "1");
    let has_region = environment
        .iter()
        .any(|(name, val)| name == "AWS_REGION" && !val.expose().is_empty());
    if !has_use_bedrock || !has_region {
        return Err(SecretError::EnvironmentConflict);
    }
    let credential = BedrockCredential::parse(value).map_err(|_| SecretError::Invalid)?;
    let target_names: &[&str] = match &credential {
        BedrockCredential::BearerToken(_) => &["AWS_BEARER_TOKEN_BEDROCK"],
        BedrockCredential::StaticKeys { session_token, .. } => {
            if session_token.is_some() {
                &[
                    "AWS_ACCESS_KEY_ID",
                    "AWS_SECRET_ACCESS_KEY",
                    "AWS_SESSION_TOKEN",
                ]
            } else {
                &["AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"]
            }
        }
    };
    if environment
        .iter()
        .any(|(name, _)| target_names.contains(&name))
    {
        return Err(SecretError::EnvironmentConflict);
    }
    credential
        .apply_to(environment)
        .map_err(|_| SecretError::Invalid)
}

fn is_egress_placeholder_value(value: &str) -> bool {
    value == "proxy-managed"
        || value.starts_with("mochiba_ph_")
        || value.starts_with("sk-ant-mochiba-")
        || value.starts_with("sk-proj-mochiba-")
        || value.starts_with("mochiba_tok_")
        || value.starts_with("AKIAMOCHIBA")
}

pub(crate) fn ensure_coherent_provider_env(
    environment: &EnvironmentVariables,
    auth_files: &[HarnessAuthFile],
) -> Result<(), SecretError> {
    if !auth_files.is_empty()
        && environment.iter().any(|(name, val)| {
            !is_egress_placeholder_value(val.expose())
                && matches!(
                    name,
                    "ANTHROPIC_API_KEY"
                        | "OPENAI_API_KEY"
                        | "CODEX_API_KEY"
                        | "ANTHROPIC_AUTH_TOKEN"
                        | "CLAUDE_CODE_OAUTH_TOKEN"
                        | "CLAUDE_CONFIG_DIR"
                        | "CODEX_HOME"
                        | "ANTHROPIC_BASE_URL"
                        | "OPENAI_BASE_URL"
                        | "CLAUDE_CODE_USE_BEDROCK"
                        | "CLAUDE_CODE_USE_VERTEX"
                        | "CLAUDE_CODE_USE_FOUNDRY"
                        | "AWS_BEARER_TOKEN_BEDROCK"
                        | "AWS_ACCESS_KEY_ID"
                        | "AWS_SECRET_ACCESS_KEY"
                        | "AWS_SESSION_TOKEN"
                        | "ANTHROPIC_BEDROCK_BASE_URL"
                )
        })
    {
        return Err(SecretError::EnvironmentConflict);
    }
    let has_bedrock_flag = environment
        .iter()
        .any(|(name, _)| name == "CLAUDE_CODE_USE_BEDROCK");
    if has_bedrock_flag {
        if !auth_files.is_empty() {
            return Err(SecretError::EnvironmentConflict);
        }
        let has_competing = environment.iter().any(|(name, val)| {
            !is_egress_placeholder_value(val.expose())
                && matches!(
                    name,
                    "ANTHROPIC_API_KEY"
                        | "ANTHROPIC_AUTH_TOKEN"
                        | "CLAUDE_CODE_OAUTH_TOKEN"
                        | "ANTHROPIC_BASE_URL"
                        | "CLAUDE_CODE_USE_VERTEX"
                        | "CLAUDE_CODE_USE_FOUNDRY"
                        | "AWS_PROFILE"
                        | "AWS_SHARED_CREDENTIALS_FILE"
                        | "AWS_CONFIG_FILE"
                )
        });
        let has_bearer = environment
            .iter()
            .any(|(name, _)| name == "AWS_BEARER_TOKEN_BEDROCK");
        let has_access = environment
            .iter()
            .any(|(name, _)| name == "AWS_ACCESS_KEY_ID");
        let has_secret = environment
            .iter()
            .any(|(name, _)| name == "AWS_SECRET_ACCESS_KEY");
        let coherent_auth =
            (has_bearer && !has_access && !has_secret) || (!has_bearer && has_access && has_secret);
        if has_competing || !coherent_auth {
            return Err(SecretError::EnvironmentConflict);
        }
    }
    Ok(())
}
