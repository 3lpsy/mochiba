use gatehouse_wire::{HarnessKind, ProviderEndpoint, ProviderProtocol};
use orch_runtime::LaunchSpec;

use crate::DriverError;

pub(crate) fn apply_provider(
    spec: &mut LaunchSpec,
    harness: HarnessKind,
    endpoint: &ProviderEndpoint,
    model: Option<&str>,
) -> Result<(), DriverError> {
    let protocol = endpoint.protocol.unwrap_or(match harness {
        HarnessKind::Acp => {
            return Err(DriverError::context(
                "provider_endpoint",
                "Generic ACP agents manage their own provider configuration",
            ));
        }
        HarnessKind::Antigravity => {
            return Err(DriverError::context(
                "provider_endpoint",
                "Antigravity uses its native Gemini endpoint",
            ));
        }
        HarnessKind::Claude => ProviderProtocol::AnthropicMessages,
        HarnessKind::Codex => ProviderProtocol::OpenAiResponses,
        HarnessKind::OpenCode => ProviderProtocol::OpenAiChatCompletions,
    });
    match (harness, protocol) {
        (HarnessKind::Claude, ProviderProtocol::AnthropicMessages) => {
            spec.environment
                .insert_plain("ANTHROPIC_BASE_URL", &endpoint.url)?;
        }
        (HarnessKind::Codex, ProviderProtocol::OpenAiResponses) => {
            spec.environment
                .insert_plain("OPENAI_BASE_URL", &endpoint.url)?;
        }
        (HarnessKind::OpenCode, _) => {
            let (npm, key) = match protocol {
                ProviderProtocol::AnthropicMessages => ("@ai-sdk/anthropic", "ANTHROPIC_API_KEY"),
                ProviderProtocol::OpenAiResponses => ("@ai-sdk/openai", "OPENAI_API_KEY"),
                ProviderProtocol::OpenAiChatCompletions => {
                    ("@ai-sdk/openai-compatible", "OPENAI_API_KEY")
                }
            };
            let models: serde_json::Map<String, serde_json::Value> = endpoint
                .models
                .iter()
                .map(String::as_str)
                .chain(model)
                .map(|id| {
                    let model = id.strip_prefix("gatehouse/").unwrap_or(id);
                    (model.to_owned(), serde_json::json!({"name":model}))
                })
                .collect();
            // A custom namespace avoids OpenCode's built-in OpenAI Responses-only loader.
            let config = serde_json::json!({"provider":{"gatehouse":{
                "npm":npm,
                "options":{"baseURL":endpoint.url,"apiKey":format!("{{env:{key}}}")},
                "models":models
            }}});
            spec.environment
                .insert_plain("OPENCODE_CONFIG_CONTENT", config.to_string())?;
        }
        _ => {
            return Err(DriverError::context(
                "provider_endpoint.protocol",
                "is not supported by the selected harness",
            ));
        }
    }
    Ok(())
}

pub(crate) fn apply_bedrock(
    spec: &mut LaunchSpec,
    harness: HarnessKind,
    bedrock: &gatehouse_wire::BedrockConfig,
) -> Result<(), DriverError> {
    if harness != HarnessKind::Claude {
        return Err(DriverError::context(
            "provider_bedrock",
            "Bedrock routing is supported only for the Claude harness",
        ));
    }
    spec.environment
        .insert_plain("CLAUDE_CODE_USE_BEDROCK", "1")?;
    spec.environment
        .insert_plain("AWS_REGION", &bedrock.region)?;
    if let Some(url) = &bedrock.endpoint {
        spec.environment
            .insert_plain("ANTHROPIC_BEDROCK_BASE_URL", url)?;
    }
    Ok(())
}
