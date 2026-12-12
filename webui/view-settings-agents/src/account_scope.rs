use gatehouse_webui_api::CredentialMetadata;
use gatehouse_wire::{CredentialOwner, CredentialPurpose};

pub(crate) fn is_compatible(
    credential: &CredentialMetadata,
    owner: &CredentialOwner,
    provider: &gatehouse_webui_api::Provider,
    existing_credential: &str,
    existing_provider: &str,
) -> bool {
    if let Some(ai) = &credential.ai {
        return ai.provider_id == provider.id
            && Some(ai.kind) == mochiba_webui_settings_core::ai_credential_scope::kind(provider)
            && &credential.owner == owner
            && credential.is_active;
    }
    if credential.id != existing_credential || provider.id != existing_provider {
        return false;
    }
    let (purpose, recipient, binding) = match provider.kind.as_str() {
        "gemini_api" => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            "GEMINI_API_KEY",
        ),
        "anthropic_api" => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            "ANTHROPIC_API_KEY",
        ),
        "open_ai_api" => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            "OPENAI_API_KEY",
        ),
        "open_code_zen" => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            "OPENCODE_API_KEY",
        ),
        "claude_subscription" => (
            CredentialPurpose::HarnessAuthFile,
            "claude",
            "HARNESS_AUTH_FILE",
        ),
        "codex_subscription" => (
            CredentialPurpose::HarnessAuthFile,
            "codex",
            "HARNESS_AUTH_FILE",
        ),
        "bedrock" => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            "BEDROCK_CREDENTIALS",
        ),
        _ => return false,
    };
    &credential.owner == owner
        && credential.is_active
        && credential
            .allowed_environment_names
            .iter()
            .any(|name| name == binding)
        && credential
            .allowed_deliveries
            .iter()
            .any(|delivery| delivery.purpose == purpose && delivery.recipient == recipient)
}
