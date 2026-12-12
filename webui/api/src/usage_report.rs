use crate::{ApiError, Client, Document, ObservedCounter, ObservedTokens, RateCard};
use gatehouse_wire::{ActorId, HarnessKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageReportQuery {
    pub since: Option<u64>,
    pub until: Option<u64>,
    pub user_id: Option<String>,
    pub provider_account_id: Option<String>,
    pub model: Option<String>,
    pub harness: Option<String>,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BillingMode {
    Api,
    Subscription,
    Unknown,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportCoverageCounts {
    pub observed: u64,
    pub partial: u64,
    pub unavailable: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BillingBucket {
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessBreakdown {
    pub harness: HarnessKind,
    pub billing_mode: BillingMode,
    pub sessions: u64,
    pub observations: u64,
    pub coverage: ReportCoverageCounts,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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
    pub ratecard: Option<Document<RateCard>>,
}

impl Client {
    pub async fn usage_report(&self, query: &UsageReportQuery) -> Result<UsageReport, ApiError> {
        let mut params = url::form_urlencoded::Serializer::new(String::new());
        if let Some(since) = query.since {
            params.append_pair("since", &since.to_string());
        }
        if let Some(until) = query.until {
            params.append_pair("until", &until.to_string());
        }
        if let Some(user_id) = query.user_id.as_deref().filter(|s| !s.trim().is_empty()) {
            params.append_pair("user_id", user_id.trim());
        }
        if let Some(account_id) = query
            .provider_account_id
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            params.append_pair("provider_account_id", account_id.trim());
        }
        if let Some(model) = query.model.as_deref().filter(|s| !s.trim().is_empty()) {
            params.append_pair("model", model.trim());
        }
        if let Some(harness) = query.harness.as_deref().filter(|s| !s.trim().is_empty()) {
            params.append_pair("harness", harness.trim());
        }
        if let Some(card) = query.ratecard.as_deref().filter(|s| !s.trim().is_empty()) {
            params.append_pair("ratecard", card.trim());
        }
        if let Some(limit) = query.limit {
            params.append_pair("limit", &limit.to_string());
        }
        let encoded = params.finish();
        let path = if encoded.is_empty() {
            "/api/v1/usage/report".to_owned()
        } else {
            format!("/api/v1/usage/report?{encoded}")
        };
        self.get(&path).await
    }
}
