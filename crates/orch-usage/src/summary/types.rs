use crate::UsageError;
use gatehouse_wire::{CounterMode, TokenCounts, UsageSource};
use serde::{Deserialize, Serialize};

/// Explicit completeness state for session or aggregate usage accounting.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageCoverage {
    /// Usage observations exist with no known gaps, truncation, or invalid intervals.
    Observed,
    /// Usage observations exist, but coverage is incomplete (missing core counters,
    /// baseline-only intervals, invalid intervals, pricing errors, or truncated scans).
    Partial,
    /// Zero usage observations were recorded; missing usage is unknown, never zero.
    #[default]
    Unavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedCounter {
    pub known: Option<u64>,
    pub missing_intervals: u64,
}

impl ObservedCounter {
    pub(super) fn add(&mut self, value: Option<u64>) -> Result<(), UsageError> {
        if let Some(value) = value {
            self.known = Some(
                self.known
                    .unwrap_or(0)
                    .checked_add(value)
                    .ok_or_else(|| UsageError::Invalid("usage total overflow".into()))?,
            );
        } else {
            self.missing_intervals += 1;
        }
        Ok(())
    }

    /// Merge another observed counter without inventing zeros for unknown inputs.
    pub fn merge(&mut self, other: &Self) -> Result<(), UsageError> {
        if let Some(value) = other.known {
            self.known = Some(
                self.known
                    .unwrap_or(0)
                    .checked_add(value)
                    .ok_or_else(|| UsageError::Invalid("usage total overflow".into()))?,
            );
        }
        self.missing_intervals = self
            .missing_intervals
            .checked_add(other.missing_intervals)
            .ok_or_else(|| UsageError::Invalid("usage interval overflow".into()))?;
        Ok(())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedTokens {
    pub input: ObservedCounter,
    pub output: ObservedCounter,
    pub cache_read: ObservedCounter,
    pub cache_write: ObservedCounter,
    pub reasoning: ObservedCounter,
}

impl ObservedTokens {
    pub(super) fn add(&mut self, value: &TokenCounts) -> Result<(), UsageError> {
        self.input.add(value.input)?;
        self.output.add(value.output)?;
        self.cache_read.add(value.cache_read)?;
        self.cache_write.add(value.cache_write)?;
        self.reasoning.add(value.reasoning)
    }

    /// Combine two token totals while keeping unknown counters distinct from zero.
    pub fn merge(&mut self, other: &Self) -> Result<(), UsageError> {
        self.input.merge(&other.input)?;
        self.output.merge(&other.output)?;
        self.cache_read.merge(&other.cache_read)?;
        self.cache_write.merge(&other.cache_write)?;
        self.reasoning.merge(&other.reasoning)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StreamSummary {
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct UsageSummary {
    pub streams: Vec<StreamSummary>,
    pub reports: u64,
    pub final_scope_totals: Vec<ReportedTotal>,
    #[serde(default)]
    pub has_observations: bool,
    #[serde(default)]
    pub coverage: UsageCoverage,
}

impl UsageSummary {
    /// Downgrade observed coverage to partial when the event scan was truncated.
    #[must_use]
    pub fn with_truncated(mut self, is_truncated: bool) -> Self {
        if is_truncated && self.coverage == UsageCoverage::Observed {
            self.coverage = UsageCoverage::Partial;
        }
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportedTotal {
    pub source: UsageSource,
    pub scopes: u64,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
    pub pricing_error: Option<String>,
}
