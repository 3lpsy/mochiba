use gatehouse_wire::{
    AccountUsageObservation, AccountUsageState, AccountUsageWindow, CounterMode, TokenCounts,
    UsageObservation, UsageSource,
};
use serde::Serialize;

use crate::data::common::{CLOCK_EPOCH_MS, Document};

#[derive(Debug, Clone, Serialize)]
pub struct UsagePage {
    pub observations: Vec<UsageObservation>,
    pub account_observations: Vec<AccountUsageObservation>,
    pub next: Option<String>,
    pub session_status: String,
    pub provider_spend: Option<serde_json::Value>,
    pub coverage: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObservedCounter {
    pub known: Option<u64>,
    pub missing_intervals: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObservedTokens {
    pub input: ObservedCounter,
    pub output: ObservedCounter,
    pub cache_read: ObservedCounter,
    pub cache_write: ObservedCounter,
    pub reasoning: ObservedCounter,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageStream {
    pub source: UsageSource,
    pub scope_id: String,
    pub mode: CounterMode,
    pub reports: u64,
    pub baseline_reports: u64,
    pub invalid_intervals: u64,
    pub is_cache_included_in_input: bool,
    pub is_reasoning_included_in_output: bool,
    pub tokens: ObservedTokens,
    pub reported: TokenCounts,
    pub estimate: Option<ObservedCounter>,
    pub pricing_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct UsageSummary {
    pub streams: Vec<UsageStream>,
    pub final_scope_totals: Vec<serde_json::Value>,
    pub reports: u64,
    pub has_observations: bool,
    pub coverage: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SessionUsage {
    pub summary: UsageSummary,
    pub has_observations: bool,
    pub coverage: String,
    pub account_observations: Vec<AccountUsageObservation>,
    pub account_label: Option<String>,
    pub is_truncated: bool,
    pub ratecard: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Rate {
    pub category: String,
    pub micro_units_per_token: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct RateCard {
    pub revision: String,
    pub unit: String,
    pub rates: Vec<Rate>,
}

pub fn usage_observation() -> UsageObservation {
    UsageObservation {
        source: UsageSource::Claude,
        scope_id: "turn-1".to_owned(),
        epoch: "epoch-1".to_owned(),
        mode: CounterMode::Cumulative,
        is_final: true,
        tokens: TokenCounts {
            input: Some(12_400),
            output: Some(1_850),
            cache_read: Some(6_200),
            cache_write: Some(800),
            reasoning: Some(420),
            is_cache_included_in_input: false,
            is_reasoning_included_in_output: false,
        },
    }
}

pub fn account_usage_observation() -> AccountUsageObservation {
    let now_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    AccountUsageObservation {
        account_ref: "acct-claude-primary".to_owned(),
        adapter_revision: "claude-v1".to_owned(),
        state: AccountUsageState::Available,
        observed_at_unix_ms: now_ms.saturating_sub(5_000),
        windows: vec![AccountUsageWindow {
            name: "5h window".to_owned(),
            unit: "percent".to_owned(),
            allowance: Some(100),
            used: Some(18),
            remaining: Some(82),
            resets_at_unix_ms: Some(now_ms + 3_600_000),
        }],
    }
}

pub fn session_usage_page() -> UsagePage {
    UsagePage {
        observations: vec![usage_observation()],
        account_observations: vec![account_usage_observation()],
        next: None,
        session_status: "ready".to_owned(),
        provider_spend: None,
        coverage: "complete".to_owned(),
    }
}

pub fn session_usage_summary() -> SessionUsage {
    let obs = usage_observation();
    let known = |value: Option<u64>| ObservedCounter {
        known: value,
        missing_intervals: 0,
    };
    SessionUsage {
        summary: UsageSummary {
            streams: vec![UsageStream {
                source: obs.source,
                scope_id: obs.scope_id,
                mode: obs.mode,
                reports: 1,
                baseline_reports: 1,
                invalid_intervals: 0,
                is_cache_included_in_input: false,
                is_reasoning_included_in_output: false,
                tokens: ObservedTokens {
                    input: known(obs.tokens.input),
                    output: known(obs.tokens.output),
                    cache_read: known(obs.tokens.cache_read),
                    cache_write: known(obs.tokens.cache_write),
                    reasoning: known(obs.tokens.reasoning),
                },
                reported: obs.tokens,
                estimate: None,
                pricing_error: None,
            }],
            final_scope_totals: Vec::new(),
            reports: 1,
            has_observations: true,
            coverage: "observed".to_owned(),
        },
        has_observations: true,
        coverage: "observed".to_owned(),
        account_observations: vec![account_usage_observation()],
        account_label: Some("Primary Claude".to_owned()),
        is_truncated: false,
        ratecard: None,
    }
}

pub fn ratecards(populated: bool) -> Vec<Document<RateCard>> {
    if !populated {
        return Vec::new();
    }
    vec![Document {
        id: "standard-2026".to_owned(),
        revision: 1,
        value: RateCard {
            revision: "2026-06".to_owned(),
            unit: "USD".to_owned(),
            rates: vec![
                Rate {
                    category: "input".to_owned(),
                    micro_units_per_token: 3,
                },
                Rate {
                    category: "output".to_owned(),
                    micro_units_per_token: 15,
                },
            ],
        },
    }]
}
