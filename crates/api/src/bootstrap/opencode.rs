use super::input::{Material, Source};
use crate::ApiError;
use gatehouse_cli::BootstrapArgs;
use gatehouse_wire::{EnsureValid, HarnessKind, ProviderEndpoint};
use zeroize::Zeroizing;

pub(super) fn sources(
    args: &BootstrapArgs,
    read: &impl Fn(&str) -> Option<String>,
) -> Result<Vec<Source>, ApiError> {
    let endpoint = args
        .opencode_base_url
        .as_ref()
        .filter(|value| !value.is_empty());
    let models = models(args.opencode_models.as_deref())?;
    let custom_key = read("GATEHOUSE_DEV_OPENCODE_API_KEY").filter(|value| !value.is_empty());
    let legacy_key = read("OPENCODE_API_KEY").filter(|value| !value.is_empty());
    let zen_key = read("GATEHOUSE_DEV_OPENCODE_ZEN_API_KEY")
        .filter(|value| !value.is_empty())
        .or_else(|| endpoint.is_none().then(|| legacy_key.clone()).flatten());
    if endpoint.is_none() && (custom_key.is_some() || !models.is_empty()) {
        return Err(ApiError::Invalid(
            "OpenCode compatible API key/models require --opencode-base-url; use the separate Zen key for OpenCode Zen",
        ));
    }
    let mut sources = Vec::new();
    if let Some(endpoint) = endpoint {
        if models.is_empty() {
            return Err(ApiError::Invalid(
                "custom OpenCode endpoints require COMPOSE_OPENCODE_MODELS or --opencode-models with at least one model ID; automatic endpoint discovery is not supported",
            ));
        }
        ProviderEndpoint {
            protocol: Some(gatehouse_wire::ProviderProtocol::OpenAiChatCompletions),
            url: endpoint.clone(),
            models: models.clone(),
        }
        .ensure_valid()
        .map_err(|_| ApiError::Invalid("invalid OpenCode compatible endpoint or model IDs"))?;
        let key = custom_key.or(legacy_key).ok_or(ApiError::Invalid(
            "OpenCode compatible endpoint requires GATEHOUSE_DEV_OPENCODE_API_KEY or legacy OPENCODE_API_KEY",
        ))?;
        sources.push(Source {
            name: "opencode-compatible-key",
            label: "Development OpenCode compatible API",
            provider: "opencode-compatible",
            provider_label: "OpenCode compatible API",
            kind: "open_ai_api",
            harnesses: vec![HarnessKind::OpenCode],
            environment: "OPENAI_API_KEY",
            recipient: "provider",
            endpoint: Some(endpoint.clone()),
            models,
            is_enabled: true,
            material: Material::Value(Zeroizing::new(key)),
        });
    }
    if let Some(key) = zen_key {
        sources.push(Source {
            name: "opencode-key",
            label: "Development OpenCode Zen",
            provider: "opencode",
            provider_label: "OpenCode Zen",
            kind: "open_code_zen",
            harnesses: vec![HarnessKind::OpenCode],
            environment: "OPENCODE_API_KEY",
            recipient: "provider",
            endpoint: None,
            models: vec![],
            is_enabled: true,
            material: Material::Value(Zeroizing::new(key)),
        });
    }
    Ok(sources)
}
fn models(raw: Option<&str>) -> Result<Vec<String>, ApiError> {
    let Some(raw) = raw.filter(|value| !value.is_empty()) else {
        return Ok(vec![]);
    };
    if raw.len() > 256 * 1024 {
        return Err(ApiError::Invalid("OpenCode model list exceeds limits"));
    }
    let models: Vec<String> = serde_json::from_str(raw)
        .map_err(|_| ApiError::Invalid("OpenCode models must be a JSON array of model IDs"))?;
    let mut unique = std::collections::BTreeSet::new();
    if models.len() > 1000
        || models.iter().any(|id| {
            id.trim().is_empty()
                || id.len() > 256
                || id.chars().any(char::is_control)
                || !unique.insert(id)
        })
    {
        return Err(ApiError::Invalid(
            "OpenCode model IDs must be unique, nonempty, and at most 256 bytes",
        ));
    }
    Ok(models)
}
