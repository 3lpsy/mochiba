use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};
use serde::{Deserialize, Serialize};

/// Missing counters remain unknown. Cache and reasoning inclusion is provider-specific.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenCounts {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning: Option<u64>,
    pub is_cache_included_in_input: bool,
    pub is_reasoning_included_in_output: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    Acp,
    Claude,
    Codex,
    OpenCode,
    Antigravity,
    Endpoint,
    Estimator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CounterMode {
    Delta,
    Cumulative,
}

/// One canonical observation; scope and epoch identify a cumulative counter baseline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageObservation {
    pub source: UsageSource,
    pub scope_id: String,
    pub epoch: String,
    pub mode: CounterMode,
    pub is_final: bool,
    pub tokens: TokenCounts,
}

impl EnsureValid for UsageObservation {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.text(&self.scope_id, "scope_id", 512);
        validation.text(&self.epoch, "epoch", 512);
        if self.tokens.is_cache_included_in_input {
            for value in [self.tokens.cache_read, self.tokens.cache_write]
                .into_iter()
                .flatten()
            {
                validation.require(
                    self.tokens.input.is_none_or(|input| value <= input),
                    "tokens",
                    "invalid_subset",
                    "cache subset exceeds input",
                );
            }
        }
        if self.tokens.is_reasoning_included_in_output {
            validation.require(
                match (self.tokens.reasoning, self.tokens.output) {
                    (Some(reasoning), Some(output)) => reasoning <= output,
                    _ => true,
                },
                "tokens",
                "invalid_subset",
                "reasoning subset exceeds output",
            );
        }
        validation.finish()
    }
}
