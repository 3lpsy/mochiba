use crate::transport::invalid;
use gatehouse_wire::{
    CounterMode, EnsureValid, TokenCounts, TurnId, UsageObservation, UsageSource,
};
use orch_driver::DriverError;
use serde_json::Value;

const INPUT_KEYS: &[&str] = &[
    "inputTokens",
    "input_tokens",
    "promptTokenCount",
    "prompt_token_count",
];
const OUTPUT_KEYS: &[&str] = &[
    "outputTokens",
    "output_tokens",
    "candidatesTokenCount",
    "candidates_token_count",
];
const CACHE_READ_KEYS: &[&str] = &[
    "cachedReadTokens",
    "cached_read_tokens",
    "cacheReadTokens",
    "cache_read_tokens",
    "cachedContentTokenCount",
    "cached_content_token_count",
];
const CACHE_WRITE_KEYS: &[&str] = &[
    "cachedWriteTokens",
    "cached_write_tokens",
    "cacheWriteTokens",
    "cache_write_tokens",
];
const REASONING_KEYS: &[&str] = &[
    "thoughtTokens",
    "thought_tokens",
    "thoughtsTokenCount",
    "thoughts_token_count",
    "reasoningTokens",
    "reasoning_tokens",
];

/// Extract a normalized usage observation from ACP `usage` or Gemini `usageMetadata` payloads.
/// Returns `Ok(None)` when no token counters are reported rather than fabricating zeros.
pub(crate) fn parse_observation(
    payload: &Value,
    turn_id: TurnId,
    provider_session: &str,
    is_final: bool,
) -> Result<Option<UsageObservation>, DriverError> {
    let Some(source) = find_usage_object(payload) else {
        return Ok(None);
    };
    let input = first_counter(source, INPUT_KEYS)?;
    let output = first_counter(source, OUTPUT_KEYS)?;
    let cache_read = first_counter(source, CACHE_READ_KEYS)?;
    let cache_write = first_counter(source, CACHE_WRITE_KEYS)?;
    let reasoning = first_counter(source, REASONING_KEYS)?;
    if input.is_none()
        && output.is_none()
        && cache_read.is_none()
        && cache_write.is_none()
        && reasoning.is_none()
    {
        return Ok(None);
    }
    let is_gemini_metadata = source.get("promptTokenCount").is_some()
        || source.get("prompt_token_count").is_some()
        || source.get("cachedContentTokenCount").is_some()
        || source.get("cached_content_token_count").is_some();
    let observation = UsageObservation {
        source: UsageSource::Antigravity,
        scope_id: turn_id.to_string(),
        epoch: provider_session.to_owned(),
        mode: CounterMode::Cumulative,
        is_final,
        tokens: TokenCounts {
            input,
            output,
            cache_read,
            cache_write,
            reasoning,
            is_cache_included_in_input: is_gemini_metadata,
            is_reasoning_included_in_output: false,
        },
    };
    observation
        .ensure_valid()
        .map_err(|_| invalid("invalid ACP usage metadata"))?;
    Ok(Some(observation))
}

fn find_usage_object(payload: &Value) -> Option<&serde_json::Map<String, Value>> {
    for candidate in [
        payload.get("usage"),
        payload.get("usageMetadata"),
        payload.pointer("/_meta/usage"),
        payload.pointer("/_meta/usageMetadata"),
    ] {
        if let Some(map) = candidate.and_then(Value::as_object) {
            return Some(map);
        }
    }
    payload.as_object().filter(|map| {
        INPUT_KEYS
            .iter()
            .chain(OUTPUT_KEYS)
            .chain(CACHE_READ_KEYS)
            .chain(CACHE_WRITE_KEYS)
            .chain(REASONING_KEYS)
            .any(|key| map.contains_key(*key))
    })
}

fn first_counter(
    map: &serde_json::Map<String, Value>,
    keys: &[&str],
) -> Result<Option<u64>, DriverError> {
    for key in keys {
        if let Some(value) = map.get(*key) {
            if value.is_null() {
                continue;
            }
            let parsed = value
                .as_u64()
                .ok_or_else(|| invalid("invalid ACP token counter"))?;
            return Ok(Some(parsed));
        }
    }
    Ok(None)
}
