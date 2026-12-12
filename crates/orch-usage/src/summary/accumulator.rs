use super::types::{
    ObservedCounter, ObservedTokens, ReportedTotal, StreamSummary, UsageCoverage, UsageSummary,
};
use crate::{RateCard, UsageError, delta_since};
use gatehouse_wire::{CounterMode, EnsureValid, TokenCounts, UsageObservation, UsageSource};
use std::collections::BTreeMap;

type StreamKey = (String, String, bool, bool);

#[derive(Default)]
pub struct UsageAccumulator {
    streams: BTreeMap<StreamKey, StreamSummary>,
    baselines: BTreeMap<(StreamKey, String), UsageObservation>,
    reports: u64,
    final_reports: BTreeMap<(String, String, String), (UsageObservation, Option<RateCard>)>,
}

impl UsageAccumulator {
    /// Keep independent sources/scopes separate rather than guessing whether their counts overlap.
    pub fn observe(
        &mut self,
        observation: UsageObservation,
        card: Option<&RateCard>,
    ) -> Result<(), UsageError> {
        observation
            .ensure_valid()
            .map_err(|error| UsageError::Invalid(error.to_string()))?;
        let key = (
            format!("{:?}:{:?}", observation.source, observation.mode),
            observation.scope_id.clone(),
            observation.tokens.is_cache_included_in_input,
            observation.tokens.is_reasoning_included_in_output,
        );
        if (!self.streams.contains_key(&key) && self.streams.len() >= 1024)
            || self.baselines.len() >= 10_000
            || self.final_reports.len() >= 10_000
            || self.reports >= 100_000
        {
            return Err(UsageError::Full);
        }
        let baseline_key = (key.clone(), observation.epoch.clone());
        let previous = self.baselines.get(&baseline_key);
        let is_baseline = observation.mode == CounterMode::Cumulative && previous.is_none();
        let delta = delta_since(&observation, previous);
        let stream = self.streams.entry(key).or_insert_with(|| StreamSummary {
            source: observation.source,
            scope_id: observation.scope_id.clone(),
            mode: observation.mode,
            reports: 0,
            baseline_reports: 0,
            invalid_intervals: 0,
            is_cache_included_in_input: observation.tokens.is_cache_included_in_input,
            is_reasoning_included_in_output: observation.tokens.is_reasoning_included_in_output,
            tokens: ObservedTokens::default(),
            reported: observation.tokens.clone(),
            estimate: card.map(|_| ObservedCounter::default()),
            pricing_error: None,
        });
        stream.reported = observation.tokens.clone();
        stream.reports += 1;
        stream.baseline_reports += u64::from(is_baseline);
        let delta = delta.unwrap_or_else(|_| {
            stream.invalid_intervals += 1;
            TokenCounts {
                is_cache_included_in_input: observation.tokens.is_cache_included_in_input,
                is_reasoning_included_in_output: observation.tokens.is_reasoning_included_in_output,
                ..TokenCounts::default()
            }
        });
        stream.tokens.add(&delta)?;
        if let (Some(card), Some(estimate)) = (card, &mut stream.estimate) {
            if let Ok(charge) = card.calculate(&delta) {
                estimate.add(charge.micro_units)?;
            } else {
                stream.pricing_error = Some(
                    "Rate categories overlap or the estimate exceeds the supported range.".into(),
                );
                estimate.add(None)?;
            }
        }
        if matches!(
            observation.source,
            UsageSource::Acp
                | UsageSource::Claude
                | UsageSource::OpenCode
                | UsageSource::Antigravity
        ) && observation.is_final
        {
            self.final_reports.insert(
                (
                    format!("{:?}", observation.source),
                    observation.scope_id.clone(),
                    observation.epoch.clone(),
                ),
                (observation.clone(), card.cloned()),
            );
        }
        if observation.mode == CounterMode::Cumulative {
            self.baselines.insert(baseline_key, observation);
        }
        self.reports += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<UsageSummary, UsageError> {
        let mut totals = BTreeMap::<String, ReportedTotal>::new();
        for ((source, _, _), (observation, card)) in self.final_reports {
            let total = totals.entry(source).or_insert_with(|| ReportedTotal {
                source: observation.source,
                scopes: 0,
                tokens: ObservedTokens::default(),
                estimate: card.as_ref().map(|_| ObservedCounter::default()),
                pricing_error: None,
            });
            total.scopes += 1;
            total.tokens.add(&observation.tokens)?;
            if let (Some(card), Some(estimate)) = (card, &mut total.estimate) {
                if let Ok(charge) = card.calculate(&observation.tokens) {
                    estimate.add(charge.micro_units)?;
                } else {
                    total.pricing_error = Some(
                        "Rate categories overlap or the estimate exceeds the supported range."
                            .into(),
                    );
                    estimate.add(None)?;
                }
            }
        }
        let streams: Vec<StreamSummary> = self.streams.into_values().collect();
        let final_scope_totals: Vec<ReportedTotal> = totals.into_values().collect();
        let has_observations = self.reports > 0;
        let coverage = compute_coverage(self.reports, &streams, &final_scope_totals);
        Ok(UsageSummary {
            streams,
            reports: self.reports,
            final_scope_totals,
            has_observations,
            coverage,
        })
    }
}

fn compute_coverage(
    reports: u64,
    streams: &[StreamSummary],
    final_scope_totals: &[ReportedTotal],
) -> UsageCoverage {
    if reports == 0 {
        return UsageCoverage::Unavailable;
    }
    if streams
        .iter()
        .any(|stream| stream.invalid_intervals > 0 || stream.pricing_error.is_some())
    {
        return UsageCoverage::Partial;
    }
    if !final_scope_totals.is_empty() {
        let partial = final_scope_totals.iter().any(|total| {
            total.pricing_error.is_some()
                || total.tokens.input.missing_intervals > 0
                || total.tokens.output.missing_intervals > 0
                || total
                    .estimate
                    .as_ref()
                    .is_some_and(|estimate| estimate.missing_intervals > 0)
        });
        return if partial {
            UsageCoverage::Partial
        } else {
            UsageCoverage::Observed
        };
    }
    let partial = streams.iter().any(|stream| {
        stream.tokens.input.missing_intervals > 0
            || stream.tokens.output.missing_intervals > 0
            || stream
                .estimate
                .as_ref()
                .is_some_and(|estimate| estimate.missing_intervals > 0)
    });
    if partial {
        UsageCoverage::Partial
    } else {
        UsageCoverage::Observed
    }
}
