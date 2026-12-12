use super::types::{
    AccountBreakdown, BillingBucket, BillingMode, HarnessBreakdown, ModelBreakdown, RateCardRef,
    ReportCoverageCounts, ReportScope, UsageReport, UserBreakdown,
};
use gatehouse_wire::{ActorId, HarnessKind};
use orch_usage::{ObservedCounter, ObservedTokens, UsageCoverage, UsageError, UsageSummary};
use std::collections::BTreeMap;

pub(super) struct SessionRollupInput {
    pub user_id: ActorId,
    pub username: Option<String>,
    pub harness: HarnessKind,
    pub model: String,
    pub account_id: Option<String>,
    pub account_label: Option<String>,
    pub provider_id: Option<String>,
    pub is_retired: bool,
    pub billing_mode: BillingMode,
    pub coverage: UsageCoverage,
    pub observations: u64,
    pub tokens: ObservedTokens,
    pub estimate: Option<ObservedCounter>,
}

#[derive(Default)]
pub(super) struct ReportAccumulator {
    coverage: ReportCoverageCounts,
    api: BillingBucket,
    subscription: BillingBucket,
    unknown_billing: BillingBucket,
    by_model: BTreeMap<(String, HarnessKind, BillingMode), ModelBreakdown>,
    by_account: BTreeMap<(Option<String>, Option<String>, BillingMode), AccountBreakdown>,
    by_user: BTreeMap<ActorId, UserBreakdown>,
    by_harness: BTreeMap<(HarnessKind, BillingMode), HarnessBreakdown>,
}

impl ReportAccumulator {
    pub(super) fn add(&mut self, input: &SessionRollupInput) -> Result<(), UsageError> {
        let estimate = (input.billing_mode == BillingMode::Api)
            .then_some(input.estimate.as_ref())
            .flatten();
        self.coverage.record(input.coverage);
        let bucket = match input.billing_mode {
            BillingMode::Api => &mut self.api,
            BillingMode::Subscription => &mut self.subscription,
            BillingMode::Unknown => &mut self.unknown_billing,
        };
        add_bucket(
            bucket,
            input.coverage,
            input.observations,
            &input.tokens,
            estimate,
        )?;
        self.add_model(input, estimate)?;
        self.add_account(input, estimate)?;
        self.add_user(input, estimate)?;
        self.add_harness(input, estimate)?;
        Ok(())
    }

    fn add_model(
        &mut self,
        input: &SessionRollupInput,
        estimate: Option<&ObservedCounter>,
    ) -> Result<(), UsageError> {
        let row = self
            .by_model
            .entry((input.model.clone(), input.harness, input.billing_mode))
            .or_insert_with(|| ModelBreakdown {
                model: input.model.clone(),
                harness: input.harness,
                billing_mode: input.billing_mode,
                sessions: 0,
                observations: 0,
                coverage: ReportCoverageCounts::default(),
                tokens: ObservedTokens::default(),
                estimate: None,
            });
        row.sessions += 1;
        row.observations += input.observations;
        row.coverage.record(input.coverage);
        row.tokens.merge(&input.tokens)?;
        merge_opt_counter(&mut row.estimate, estimate)
    }

    fn add_account(
        &mut self,
        input: &SessionRollupInput,
        estimate: Option<&ObservedCounter>,
    ) -> Result<(), UsageError> {
        let row = self
            .by_account
            .entry((
                input.account_id.clone(),
                input.provider_id.clone(),
                input.billing_mode,
            ))
            .or_insert_with(|| AccountBreakdown {
                account_id: input.account_id.clone(),
                account_label: input.account_label.clone(),
                provider_id: input.provider_id.clone(),
                billing_mode: input.billing_mode,
                is_retired: input.is_retired,
                sessions: 0,
                observations: 0,
                coverage: ReportCoverageCounts::default(),
                tokens: ObservedTokens::default(),
                estimate: None,
            });
        if row.account_label.is_none() {
            row.account_label.clone_from(&input.account_label);
        }
        row.is_retired |= input.is_retired;
        row.sessions += 1;
        row.observations += input.observations;
        row.coverage.record(input.coverage);
        row.tokens.merge(&input.tokens)?;
        merge_opt_counter(&mut row.estimate, estimate)
    }

    fn add_user(
        &mut self,
        input: &SessionRollupInput,
        estimate: Option<&ObservedCounter>,
    ) -> Result<(), UsageError> {
        let row = self
            .by_user
            .entry(input.user_id)
            .or_insert_with(|| UserBreakdown {
                user_id: input.user_id,
                username: input.username.clone(),
                sessions: 0,
                observations: 0,
                coverage: ReportCoverageCounts::default(),
                api_tokens: ObservedTokens::default(),
                api_estimate: None,
                subscription_tokens: ObservedTokens::default(),
            });
        row.sessions += 1;
        row.observations += input.observations;
        row.coverage.record(input.coverage);
        match input.billing_mode {
            BillingMode::Subscription => row.subscription_tokens.merge(&input.tokens),
            BillingMode::Api | BillingMode::Unknown => {
                row.api_tokens.merge(&input.tokens)?;
                merge_opt_counter(&mut row.api_estimate, estimate)
            }
        }
    }

    fn add_harness(
        &mut self,
        input: &SessionRollupInput,
        estimate: Option<&ObservedCounter>,
    ) -> Result<(), UsageError> {
        let row = self
            .by_harness
            .entry((input.harness, input.billing_mode))
            .or_insert_with(|| HarnessBreakdown {
                harness: input.harness,
                billing_mode: input.billing_mode,
                sessions: 0,
                observations: 0,
                coverage: ReportCoverageCounts::default(),
                tokens: ObservedTokens::default(),
                estimate: None,
            });
        row.sessions += 1;
        row.observations += input.observations;
        row.coverage.record(input.coverage);
        row.tokens.merge(&input.tokens)?;
        merge_opt_counter(&mut row.estimate, estimate)
    }

    pub(super) fn finish(
        self,
        scope: ReportScope,
        is_truncated: bool,
        sessions_scanned: u64,
        sessions_matched: u64,
        ratecard: Option<RateCardRef>,
    ) -> UsageReport {
        UsageReport {
            scope,
            is_truncated,
            sessions_scanned,
            sessions_matched,
            coverage: self.coverage,
            api: self.api,
            subscription: self.subscription,
            unknown_billing: self.unknown_billing,
            by_model: self.by_model.into_values().collect(),
            by_account: self.by_account.into_values().collect(),
            by_user: self.by_user.into_values().collect(),
            by_harness: self.by_harness.into_values().collect(),
            ratecard,
            provider_spend: None,
        }
    }
}

pub(super) fn extract_session_totals(
    summary: &UsageSummary,
) -> Result<(ObservedTokens, Option<ObservedCounter>), UsageError> {
    let mut tokens = ObservedTokens::default();
    let mut estimate = None;
    if summary.final_scope_totals.is_empty() {
        for stream in &summary.streams {
            tokens.merge(&stream.tokens)?;
            merge_opt_counter(&mut estimate, stream.estimate.as_ref())?;
        }
    } else {
        for total in &summary.final_scope_totals {
            tokens.merge(&total.tokens)?;
            merge_opt_counter(&mut estimate, total.estimate.as_ref())?;
        }
    }
    Ok((tokens, estimate))
}

fn add_bucket(
    bucket: &mut BillingBucket,
    coverage: UsageCoverage,
    observations: u64,
    tokens: &ObservedTokens,
    estimate: Option<&ObservedCounter>,
) -> Result<(), UsageError> {
    bucket.sessions += 1;
    bucket.observations += observations;
    bucket.coverage.record(coverage);
    bucket.tokens.merge(tokens)?;
    merge_opt_counter(&mut bucket.estimate, estimate)
}

fn merge_opt_counter(
    target: &mut Option<ObservedCounter>,
    source: Option<&ObservedCounter>,
) -> Result<(), UsageError> {
    if let Some(source) = source {
        target
            .get_or_insert_with(ObservedCounter::default)
            .merge(source)?;
    }
    Ok(())
}
