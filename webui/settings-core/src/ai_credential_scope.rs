use gatehouse_webui_api::{CredentialMetadata, Delivery, Provider};
use gatehouse_wire::{
    AiCredentialBinding, AiCredentialKind, CredentialOwner, CredentialPurpose, HarnessKind,
    ProfileId, ProviderProtocol, RequestId,
};

pub fn kind(provider: &Provider) -> Option<AiCredentialKind> {
    Some(match provider.kind.as_str() {
        "anthropic_api" | "open_ai_api" | "gemini_api" => AiCredentialKind::ApiKey,
        "claude_subscription" => AiCredentialKind::ClaudeSubscription,
        "codex_subscription" => AiCredentialKind::CodexSubscription,
        "open_code_zen" => AiCredentialKind::OpenCodeZen,
        "bedrock" => AiCredentialKind::Bedrock,
        _ => return None,
    })
}
pub fn label(kind: AiCredentialKind) -> &'static str {
    match kind {
        AiCredentialKind::ApiKey => "API key",
        AiCredentialKind::ClaudeSubscription => "Claude subscription",
        AiCredentialKind::CodexSubscription => "Codex subscription",
        AiCredentialKind::OpenCodeZen => "OpenCode Zen key",
        AiCredentialKind::Bedrock => "Bedrock credentials",
    }
}
pub fn protocols(provider: &Provider) -> Vec<ProviderProtocol> {
    if !provider.endpoints.is_empty() {
        return provider
            .endpoints
            .iter()
            .map(|endpoint| endpoint.protocol)
            .collect();
    }
    match provider.kind.as_str() {
        "anthropic_api" => vec![ProviderProtocol::AnthropicMessages],
        "open_ai_api" => vec![
            ProviderProtocol::OpenAiResponses,
            ProviderProtocol::OpenAiChatCompletions,
        ],
        _ => vec![],
    }
}
pub fn harnesses(provider: &Provider) -> Vec<HarnessKind> {
    if provider.kind == "gemini_api" {
        return vec![HarnessKind::Antigravity];
    }
    match kind(provider) {
        Some(AiCredentialKind::ApiKey) => [
            HarnessKind::Claude,
            HarnessKind::Codex,
            HarnessKind::OpenCode,
        ]
        .into_iter()
        .filter(|harness| {
            protocols(provider)
                .iter()
                .any(|protocol| protocol.is_harness_supported(*harness))
        })
        .collect(),
        Some(AiCredentialKind::ClaudeSubscription | AiCredentialKind::Bedrock) => {
            vec![HarnessKind::Claude]
        }
        Some(AiCredentialKind::CodexSubscription) => vec![HarnessKind::Codex],
        Some(AiCredentialKind::OpenCodeZen) => vec![HarnessKind::OpenCode],
        None => vec![],
    }
}
pub fn metadata(
    provider: &Provider,
    name: String,
    owner: CredentialOwner,
    profiles: Vec<ProfileId>,
) -> Option<CredentialMetadata> {
    let kind = kind(provider)?;
    let (purpose, recipient, names) = match kind {
        AiCredentialKind::ApiKey if provider.kind == "gemini_api" => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            vec!["GEMINI_API_KEY".to_owned()],
        ),
        AiCredentialKind::ApiKey => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            protocols(provider)
                .iter()
                .map(|protocol| protocol.environment_name().to_owned())
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect(),
        ),
        AiCredentialKind::ClaudeSubscription => (
            CredentialPurpose::HarnessAuthFile,
            "claude",
            vec!["HARNESS_AUTH_FILE".into()],
        ),
        AiCredentialKind::CodexSubscription => (
            CredentialPurpose::HarnessAuthFile,
            "codex",
            vec!["HARNESS_AUTH_FILE".into()],
        ),
        AiCredentialKind::OpenCodeZen => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            vec!["OPENCODE_API_KEY".into()],
        ),
        AiCredentialKind::Bedrock => (
            CredentialPurpose::HarnessEnvironment,
            "provider",
            vec!["BEDROCK_CREDENTIALS".into()],
        ),
    };
    Some(CredentialMetadata {
        git: None,
        ai: Some(AiCredentialBinding {
            provider_id: provider.id.clone(),
            kind,
        }),
        id: RequestId::new().to_string(),
        label: name,
        owner,
        is_active: true,
        allowed_profiles: profiles,
        allowed_harnesses: harnesses(provider),
        allowed_environment_names: names,
        allowed_deliveries: vec![Delivery {
            purpose,
            recipient: recipient.into(),
        }],
    })
}

#[cfg(test)]
mod tests;
