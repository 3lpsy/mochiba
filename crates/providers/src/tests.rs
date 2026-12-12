use crate::{Provider, ProviderKind, ProviderModel};
use gatehouse_wire::HarnessKind;

#[test]
fn canonical_models_are_adapted_to_harness() {
    let provider = Provider {
        endpoints: vec![],
        id: "anthropic".into(),
        label: "Anthropic API".into(),
        kind: ProviderKind::AnthropicApi,
        endpoint: None,
        bedrock: None,
        enabled: true,
        models: vec![],
    };
    assert_eq!(
        provider
            .model_for_harness(HarnessKind::OpenCode, "test-model")
            .unwrap(),
        "anthropic/test-model"
    );
    assert_eq!(
        provider
            .model_for_harness(HarnessKind::Claude, "anthropic/test-model")
            .unwrap(),
        "test-model"
    );
    assert_eq!(
        provider
            .model_for_harness(HarnessKind::Claude, "discovered-model")
            .unwrap(),
        "discovered-model"
    );
}

#[test]
fn gateway_protocol_selection_preserves_upstream_model_aliases() {
    let provider = Provider {
        id: "gateway".into(),
        label: "Gateway".into(),
        kind: ProviderKind::OpenAiApi,
        enabled: true,
        models: vec![ProviderModel {
            id: "gateway-model".into(),
            label: "Gateway model".into(),
        }],
        endpoint: None,
        bedrock: None,
        endpoints: vec![
            gatehouse_wire::ProviderConnection {
                protocol: gatehouse_wire::ProviderProtocol::AnthropicMessages,
                url: "https://gateway.example.test/anthropic".into(),
            },
            gatehouse_wire::ProviderConnection {
                protocol: gatehouse_wire::ProviderProtocol::OpenAiResponses,
                url: "https://gateway.example.test/v1".into(),
            },
        ],
    };
    assert!(provider.is_harness_supported(HarnessKind::Claude));
    assert!(provider.is_harness_supported(HarnessKind::Codex));
    assert_eq!(
        provider.environment_for(HarnessKind::Claude),
        Some("ANTHROPIC_API_KEY")
    );
    assert_eq!(
        provider.environment_for(HarnessKind::Codex),
        Some("OPENAI_API_KEY")
    );
    assert_eq!(provider.provider_id_for(HarnessKind::OpenCode), "gatehouse");
    assert_eq!(
        provider
            .model_for_harness(HarnessKind::Claude, "openai/model-alias")
            .unwrap(),
        "openai/model-alias"
    );
    assert_eq!(
        provider
            .model_for_harness(HarnessKind::OpenCode, "gatehouse/openai/model-alias")
            .unwrap(),
        "gatehouse/openai/model-alias"
    );
}

#[test]
fn bedrock_provider_validates_region_endpoint_and_claude_only_support() {
    let valid = Provider {
        id: "bedrock-prod".into(),
        label: "Bedrock".into(),
        kind: ProviderKind::Bedrock,
        enabled: true,
        models: vec![ProviderModel {
            id: "us.anthropic.claude-sonnet-4-20250514-v1:0".into(),
            label: "Claude Sonnet 4".into(),
        }],
        endpoint: None,
        endpoints: vec![],
        bedrock: Some(gatehouse_wire::BedrockConfig {
            region: "us-east-1".into(),
            endpoint: Some("https://bedrock-runtime.us-east-1.amazonaws.com".into()),
        }),
    };
    assert!(valid.ensure_valid().is_ok());
    assert!(valid.is_harness_supported(HarnessKind::Claude));
    assert!(!valid.is_harness_supported(HarnessKind::Codex));
    assert!(!valid.is_harness_supported(HarnessKind::OpenCode));
    assert!(!valid.is_harness_supported(HarnessKind::Antigravity));
    assert_eq!(
        valid.environment_for(HarnessKind::Claude),
        Some("BEDROCK_CREDENTIALS")
    );
    assert_eq!(
        valid
            .model_for_harness(
                HarnessKind::Claude,
                "amazon-bedrock/us.anthropic.claude-sonnet-4-20250514-v1:0"
            )
            .unwrap(),
        "us.anthropic.claude-sonnet-4-20250514-v1:0"
    );

    // Missing bedrock config is rejected.
    let mut missing = valid.clone();
    missing.bedrock = None;
    assert!(missing.ensure_valid().is_err());

    // Invalid region is rejected.
    let mut bad_region = valid.clone();
    bad_region.bedrock.as_mut().unwrap().region = "US-EAST-1".into();
    assert!(bad_region.ensure_valid().is_err());

    // Plain HTTP custom endpoint is rejected.
    let mut bad_endpoint = valid.clone();
    bad_endpoint.bedrock.as_mut().unwrap().endpoint = Some("http://bedrock.example.test".into());
    assert!(bad_endpoint.ensure_valid().is_err());

    // Non-Bedrock provider with bedrock config is rejected.
    let mut wrong_kind = valid;
    wrong_kind.kind = ProviderKind::AnthropicApi;
    assert!(wrong_kind.ensure_valid().is_err());
}
