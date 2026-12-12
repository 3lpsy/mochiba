//! Edge-case and empty session usage summary fixtures.

use gatehouse_wire::{
    AccountUsageObservation, AccountUsageState, AccountUsageWindow, CounterMode, TokenCounts,
    UsageSource,
};
use serde_json::json;

use crate::data::common::CLOCK_EPOCH_MS;
use crate::data::usage::{
    ObservedCounter, ObservedTokens, SessionUsage, UsageStream, UsageSummary, ratecards,
};

pub fn usage_edge_summary() -> SessionUsage {
    let now_ms = u64::try_from(CLOCK_EPOCH_MS).unwrap_or(0);
    let card = ratecards(true).into_iter().next();
    let tokens = ObservedTokens {
        input: ObservedCounter {
            known: Some(24_800),
            missing_intervals: 1,
        },
        output: ObservedCounter {
            known: Some(4_200),
            missing_intervals: 0,
        },
        cache_read: ObservedCounter {
            known: Some(11_000),
            missing_intervals: 0,
        },
        cache_write: ObservedCounter {
            known: Some(1_200),
            missing_intervals: 0,
        },
        reasoning: ObservedCounter {
            known: Some(950),
            missing_intervals: 0,
        },
    };
    SessionUsage {
        summary: UsageSummary {
            streams: vec![UsageStream {
                source: UsageSource::Claude,
                scope_id: "turn-1".to_owned(),
                mode: CounterMode::Cumulative,
                reports: 4,
                baseline_reports: 1,
                invalid_intervals: 1,
                is_cache_included_in_input: true,
                is_reasoning_included_in_output: true,
                tokens: tokens.clone(),
                reported: TokenCounts {
                    input: Some(24_800),
                    output: Some(4_200),
                    cache_read: Some(11_000),
                    cache_write: Some(1_200),
                    reasoning: Some(950),
                    is_cache_included_in_input: true,
                    is_reasoning_included_in_output: true,
                },
                estimate: Some(ObservedCounter {
                    known: Some(137_400),
                    missing_intervals: 1,
                }),
                pricing_error: None,
            }],
            final_scope_totals: vec![json!({
                "source": UsageSource::Claude,
                "scopes": 2,
                "tokens": tokens,
                "estimate": { "known": 137_400, "missing_intervals": 1 },
                "pricing_error": null
            })],
            reports: 4,
            has_observations: true,
            coverage: "partial".to_owned(),
        },
        has_observations: true,
        coverage: "partial".to_owned(),
        account_observations: vec![
            AccountUsageObservation {
                account_ref: "acct-claude-primary".to_owned(),
                adapter_revision: "claude-v1".to_owned(),
                state: AccountUsageState::Available,
                observed_at_unix_ms: now_ms.saturating_sub(10_000),
                windows: vec![AccountUsageWindow {
                    name: "Weekly quota".to_owned(),
                    unit: "basis_points".to_owned(),
                    allowance: Some(10_000),
                    used: Some(6_450),
                    remaining: Some(3_550),
                    resets_at_unix_ms: None,
                }],
            },
            AccountUsageObservation {
                account_ref: "acct-claude-backup".to_owned(),
                adapter_revision: "claude-v1".to_owned(),
                state: AccountUsageState::Stale,
                observed_at_unix_ms: now_ms.saturating_sub(7_200_000),
                windows: Vec::new(),
            },
        ],
        account_label: Some("Primary Claude".to_owned()),
        is_truncated: true,
        ratecard: card.and_then(|doc| serde_json::to_value(doc).ok()),
    }
}

pub fn usage_empty_summary() -> SessionUsage {
    SessionUsage {
        summary: UsageSummary {
            streams: Vec::new(),
            final_scope_totals: Vec::new(),
            reports: 0,
            has_observations: false,
            coverage: "unavailable".to_owned(),
        },
        has_observations: false,
        coverage: "unavailable".to_owned(),
        account_observations: Vec::new(),
        account_label: None,
        is_truncated: false,
        ratecard: None,
    }
}
