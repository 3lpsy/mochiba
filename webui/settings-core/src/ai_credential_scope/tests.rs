use super::{harnesses, metadata};
use gatehouse_webui_api::Provider;
use gatehouse_wire::{
    AiCredentialKind, CredentialOwner, HarnessKind, ProviderConnection, ProviderProtocol,
};

fn provider(kind: &str) -> Provider {
    Provider {
        id: "provider-a".into(),
        label: "Provider A".into(),
        kind: kind.into(),
        enabled: true,
        is_destination_locked: false,
        endpoint: None,
        endpoints: vec![],
        bedrock: None,
        models: vec![],
    }
}

#[test]
fn subscription_credentials_bind_their_provider_and_native_harness() {
    for (kind, credential_kind, harness, recipient) in [
        (
            "claude_subscription",
            AiCredentialKind::ClaudeSubscription,
            HarnessKind::Claude,
            "claude",
        ),
        (
            "codex_subscription",
            AiCredentialKind::CodexSubscription,
            HarnessKind::Codex,
            "codex",
        ),
    ] {
        let metadata = metadata(
            &provider(kind),
            "Subscription".into(),
            CredentialOwner::Server,
            vec![],
        )
        .unwrap();
        let binding = metadata.ai.unwrap();
        assert_eq!(binding.provider_id, "provider-a");
        assert_eq!(binding.kind, credential_kind);
        assert_eq!(metadata.allowed_harnesses, vec![harness]);
        assert_eq!(
            metadata.allowed_environment_names,
            vec!["HARNESS_AUTH_FILE"]
        );
        assert_eq!(metadata.allowed_deliveries[0].recipient, recipient);
    }
}

#[test]
fn gateway_credentials_enable_only_harnesses_with_declared_protocols() {
    let mut value = provider("open_ai_api");
    value.endpoints.push(ProviderConnection {
        protocol: ProviderProtocol::OpenAiChatCompletions,
        url: "https://gateway.example.com/v1".into(),
    });
    assert_eq!(harnesses(&value), vec![HarnessKind::OpenCode]);
    value.endpoints.extend([
        ProviderConnection {
            protocol: ProviderProtocol::OpenAiResponses,
            url: "https://gateway.example.com/v1".into(),
        },
        ProviderConnection {
            protocol: ProviderProtocol::AnthropicMessages,
            url: "https://gateway.example.com".into(),
        },
    ]);
    let metadata = metadata(
        &value,
        "Gateway key".into(),
        CredentialOwner::Server,
        vec![],
    )
    .unwrap();
    assert_eq!(metadata.ai.unwrap().kind, AiCredentialKind::ApiKey);
    assert_eq!(
        metadata.allowed_harnesses,
        vec![
            HarnessKind::Claude,
            HarnessKind::Codex,
            HarnessKind::OpenCode
        ]
    );
    assert_eq!(
        metadata.allowed_environment_names,
        vec!["ANTHROPIC_API_KEY", "OPENAI_API_KEY"]
    );
    assert_eq!(metadata.allowed_deliveries.len(), 1);
    assert_eq!(metadata.allowed_deliveries[0].recipient, "provider");
}

#[test]
fn gemini_key_is_scoped_to_the_antigravity_process() {
    let metadata = metadata(
        &provider("gemini_api"),
        "Gemini".into(),
        CredentialOwner::Server,
        vec![],
    )
    .unwrap();
    assert_eq!(metadata.ai.unwrap().kind, AiCredentialKind::ApiKey);
    assert_eq!(metadata.allowed_harnesses, [HarnessKind::Antigravity]);
    assert_eq!(metadata.allowed_environment_names, ["GEMINI_API_KEY"]);
    assert_eq!(metadata.allowed_deliveries[0].recipient, "provider");
}

#[test]
fn bedrock_credential_is_scoped_to_claude_with_fixed_delivery_binding() {
    let mut value = provider("bedrock");
    value.bedrock = Some(gatehouse_wire::BedrockConfig {
        region: "us-east-1".into(),
        endpoint: None,
    });
    let metadata = metadata(
        &value,
        "Bedrock key".into(),
        CredentialOwner::Server,
        vec![],
    )
    .unwrap();
    assert_eq!(metadata.ai.unwrap().kind, AiCredentialKind::Bedrock);
    assert_eq!(metadata.allowed_harnesses, [HarnessKind::Claude]);
    assert_eq!(metadata.allowed_environment_names, ["BEDROCK_CREDENTIALS"]);
    assert_eq!(metadata.allowed_deliveries[0].recipient, "provider");
}
