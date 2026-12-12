use crate::{ApiError, Client, Document};
use gatehouse_wire::{AccountUsageObservation, CounterMode, SessionId, UsageSource};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rate {
    pub category: String,
    pub micro_units_per_token: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RateCard {
    pub revision: String,
    pub unit: String,
    pub rates: Vec<Rate>,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedCounter {
    pub known: Option<u64>,
    pub missing_intervals: u64,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ObservedTokens {
    pub input: ObservedCounter,
    pub output: ObservedCounter,
    pub cache_read: ObservedCounter,
    pub cache_write: ObservedCounter,
    pub reasoning: ObservedCounter,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    pub reported: gatehouse_wire::TokenCounts,
    pub estimate: Option<ObservedCounter>,
    pub pricing_error: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReportedTotal {
    pub source: UsageSource,
    pub scopes: u64,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
    pub pricing_error: Option<String>,
}
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageCoverage {
    Observed,
    Partial,
    #[default]
    Unavailable,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSummary {
    pub streams: Vec<UsageStream>,
    pub final_scope_totals: Vec<ReportedTotal>,
    pub reports: u64,
    #[serde(default)]
    pub has_observations: bool,
    #[serde(default)]
    pub coverage: UsageCoverage,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionUsage {
    pub summary: UsageSummary,
    #[serde(default)]
    pub has_observations: bool,
    #[serde(default)]
    pub coverage: UsageCoverage,
    pub account_observations: Vec<AccountUsageObservation>,
    pub account_label: Option<String>,
    pub is_truncated: bool,
    pub ratecard: Option<Document<RateCard>>,
}
impl Client {
    pub async fn ratecards(&self) -> Result<Vec<Document<RateCard>>, ApiError> {
        self.get("/api/v1/ratecards").await
    }
    pub async fn session_usage(
        &self,
        id: SessionId,
        card: Option<&str>,
    ) -> Result<SessionUsage, ApiError> {
        let mut path = format!("/api/v1/sessions/{id}/usage/summary");
        if let Some(card) = card {
            crate::request::segment(card)?;
            path.push('?');
            path.push_str(
                &url::form_urlencoded::Serializer::new(String::new())
                    .append_pair("ratecard", card)
                    .finish(),
            );
        }
        self.get(&path).await
    }
}
