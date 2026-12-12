use gatehouse_wire::{ActorId, HarnessKind};
use mochiba_providers::ProviderKind;
use orch_usage::{ObservedCounter, ObservedTokens, RateCard, UsageCoverage};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportQuery {
    pub since: Option<u64>,
    pub until: Option<u64>,
    pub user_id: Option<String>,
    pub provider_account_id: Option<String>,
    pub model: Option<String>,
    pub harness: Option<HarnessKind>,
    pub ratecard: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportScope {
    #[serde(rename = "self")]
    Own,
    Organization,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillingMode {
    Api,
    Subscription,
    Unknown,
}

impl BillingMode {
    pub(super) fn from_provider_kind(kind: Option<ProviderKind>) -> Self {
        match kind {
            Some(kind) if kind.is_subscription() => Self::Subscription,
            Some(_) => Self::Api,
            None => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportCoverageCounts {
    pub observed: u64,
    pub partial: u64,
    pub unavailable: u64,
}

impl ReportCoverageCounts {
    pub(super) fn record(&mut self, coverage: UsageCoverage) {
        match coverage {
            UsageCoverage::Observed => self.observed += 1,
            UsageCoverage::Partial => self.partial += 1,
            UsageCoverage::Unavailable => self.unavailable += 1,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BillingBucket {
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelBreakdown {
    pub model: String,
    pub harness: HarnessKind,
    pub billing_mode: BillingMode,
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AccountBreakdown {
    pub account_id: Option<String>,
    pub account_label: Option<String>,
    pub provider_id: Option<String>,
    pub billing_mode: BillingMode,
    pub is_retired: bool,
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserBreakdown {
    pub user_id: ActorId,
    pub username: Option<String>,
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub api_tokens: ObservedTokens,
    pub api_estimate: Option<ObservedCounter>,
    pub subscription_tokens: ObservedTokens,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HarnessBreakdown {
    pub harness: HarnessKind,
    pub billing_mode: BillingMode,
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RateCardRef {
    pub id: String,
    pub revision: u64,
    pub value: RateCard,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageReport {
    pub scope: ReportScope,
    pub is_truncated: bool,
    pub sessions_scanned: u64,
    pub sessions_matched: u64,
    pub coverage: ReportCoverageCounts,
    pub api: BillingBucket,
    pub subscription: BillingBucket,
    pub unknown_billing: BillingBucket,
    pub by_model: Vec<ModelBreakdown>,
    pub by_account: Vec<AccountBreakdown>,
    pub by_user: Vec<UserBreakdown>,
    pub by_harness: Vec<HarnessBreakdown>,
    pub ratecard: Option<RateCardRef>,
    pub provider_spend: Option<Value>,
}
