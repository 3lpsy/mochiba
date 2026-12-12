use crate::{
    FullJournalPolicy, Journal, Rate, RateCard, TokenCategory, UsageCoverage, UsageError,
    UsageRecord,
};
use gatehouse_wire::{
    ActorId, CounterMode, SessionId, TokenCounts, TurnId, UsageObservation, UsageSource,
};

fn record() -> UsageRecord {
    UsageRecord {
        session_id: SessionId::new(),
        owner_id: ActorId::new(),
        turn_id: TurnId::new(),
        sequence: 1,
        observation: UsageObservation {
            source: UsageSource::Codex,
            scope_id: "thread-1".into(),
            epoch: "thread-1".into(),
            mode: CounterMode::Cumulative,
            is_final: false,
            tokens: TokenCounts {
                input: Some(10),
                output: Some(0),
                ..TokenCounts::default()
            },
        },
    }
}

#[test]
fn journal_survives_restart_deduplicates_and_rejects_conflicts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("usage.json");
    let original = record();
    let mut journal = Journal::open(&path, 4096).unwrap();
    assert!(journal.append(original.owner_id, original.clone()).unwrap());
    assert!(!journal.append(original.owner_id, original.clone()).unwrap());
    assert!(Journal::open(&path, 4096).is_err());
    drop(journal);
    let mut journal = Journal::open(&path, 4096).unwrap();
    assert_eq!(
        journal
            .records(original.owner_id, original.session_id)
            .unwrap(),
        vec![original.clone()]
    );
    assert!(matches!(
        journal.records(ActorId::new(), original.session_id),
        Err(UsageError::Denied)
    ));
    let mut changed = original.clone();
    changed.observation.tokens.input = Some(100);
    assert!(matches!(
        journal.append(original.owner_id, changed),
        Err(UsageError::Conflict)
    ));
    assert!(matches!(
        journal.append(ActorId::new(), original),
        Err(UsageError::Denied)
    ));
}

#[test]
fn full_journal_preserves_previous_records() {
    let directory = tempfile::tempdir().unwrap();
    let mut journal = Journal::open(&directory.path().join("usage.json"), 1024).unwrap();
    let original = record();
    journal.append(original.owner_id, original.clone()).unwrap();
    let mut large = original.clone();
    large.sequence = 2;
    large.observation.scope_id = "x".repeat(512);
    assert!(matches!(
        journal.append(original.owner_id, large),
        Err(UsageError::Full)
    ));
    assert_eq!(
        journal
            .records(original.owner_id, original.session_id)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn fixed_point_custom_rates_preserve_unknown_and_zero() {
    let card = RateCard {
        revision: "v1".into(),
        unit: "compute".into(),
        rates: vec![
            Rate {
                category: TokenCategory::UncachedInput,
                micro_units_per_token: 1000,
            },
            Rate {
                category: TokenCategory::Output,
                micro_units_per_token: 4000,
            },
        ],
    };
    let tokens = TokenCounts {
        input: Some(1000),
        output: Some(250),
        ..TokenCounts::default()
    };
    assert_eq!(
        card.calculate(&tokens).unwrap().micro_units,
        Some(2_000_000)
    );
    assert_eq!(
        card.calculate(&TokenCounts::default()).unwrap().micro_units,
        None
    );
    assert_eq!(
        card.calculate(&TokenCounts {
            input: Some(0),
            output: Some(0),
            ..tokens.clone()
        })
        .unwrap()
        .micro_units,
        Some(0)
    );
    let cached = TokenCounts {
        cache_read: Some(100),
        cache_write: Some(50),
        is_cache_included_in_input: true,
        ..tokens
    };
    assert_eq!(
        card.calculate(&cached).unwrap().micro_units,
        Some(1_850_000)
    );
}

#[test]
fn cumulative_samples_require_matching_baselines_and_never_sum_snapshots() {
    let baseline = record().observation;
    assert_eq!(crate::delta_since(&baseline, None).unwrap().input, None);
    let mut next = baseline.clone();
    next.tokens.input = Some(15);
    assert_eq!(
        crate::delta_since(&next, Some(&baseline)).unwrap().input,
        Some(5)
    );
    next.tokens.input = Some(9);
    assert!(crate::delta_since(&next, Some(&baseline)).is_err());
    next.epoch = "restart".into();
    assert!(crate::delta_since(&next, Some(&baseline)).is_err());
}

#[test]
fn pricing_rejects_overlapping_categories_and_overflow() {
    let mut card = RateCard {
        revision: "v1".into(),
        unit: "USD".into(),
        rates: vec![
            Rate {
                category: TokenCategory::Input,
                micro_units_per_token: 1,
            },
            Rate {
                category: TokenCategory::CacheRead,
                micro_units_per_token: 1,
            },
        ],
    };
    let tokens = TokenCounts {
        input: Some(10),
        cache_read: Some(5),
        is_cache_included_in_input: true,
        ..Default::default()
    };
    assert!(card.calculate(&tokens).is_err());
    card.rates.pop();
    card.rates[0].micro_units_per_token = u64::MAX;
    assert!(card.calculate(&tokens).is_err());
}

#[test]
fn summary_separates_reported_final_scopes_from_unknown_baseline_prices() {
    let mut usage = crate::UsageAccumulator::default();
    let card = RateCard {
        revision: "internal-v1".into(),
        unit: "compute".into(),
        rates: vec![
            Rate {
                category: TokenCategory::Input,
                micro_units_per_token: 2,
            },
            Rate {
                category: TokenCategory::Output,
                micro_units_per_token: 4,
            },
        ],
    };
    for scope in ["turn-a", "turn-b"] {
        let mut observation = record().observation;
        observation.source = UsageSource::Claude;
        observation.scope_id = scope.into();
        observation.is_final = true;
        observation.tokens.input = Some(7);
        observation.tokens.output = Some(3);
        observation.tokens.cache_read = Some(11);
        observation.tokens.cache_write = Some(2);
        usage.observe(observation.clone(), Some(&card)).unwrap();
        usage.observe(observation, Some(&card)).unwrap();
    }
    let summary = usage.finish().unwrap();
    let totals = &summary.final_scope_totals[0];
    assert_eq!(totals.scopes, 2);
    assert_eq!(totals.estimate.as_ref().unwrap().known, Some(52));
    assert_eq!(totals.estimate.as_ref().unwrap().missing_intervals, 0);
    assert_eq!(totals.tokens.input.known, Some(14));
    assert_eq!(totals.tokens.output.known, Some(6));
    assert_eq!(totals.tokens.cache_read.known, Some(22));
    for stream in summary.streams {
        assert_eq!(stream.tokens.input.known, Some(0));
        assert_eq!(stream.tokens.input.missing_intervals, 1);
        assert_eq!(stream.estimate.unwrap().missing_intervals, 1);
        assert_eq!(stream.reported.input, Some(7));
    }
}

#[test]
fn summary_handles_epochs_resets_unknowns_and_independent_sources() {
    let mut usage = crate::UsageAccumulator::default();
    let mut observation = record().observation;
    for count in [10, 15, 2, 5] {
        observation.tokens.input = Some(count);
        usage.observe(observation.clone(), None).unwrap();
    }
    observation.epoch = "new-epoch".into();
    observation.tokens.input = Some(20);
    usage.observe(observation.clone(), None).unwrap();
    observation.tokens.input = Some(22);
    usage.observe(observation.clone(), None).unwrap();
    observation.source = UsageSource::Endpoint;
    observation.mode = CounterMode::Delta;
    observation.tokens.input = None;
    usage.observe(observation.clone(), None).unwrap();
    observation.tokens.input = Some(4);
    usage.observe(observation, None).unwrap();
    let summary = usage.finish().unwrap();
    let codex = summary
        .streams
        .iter()
        .find(|stream| stream.source == UsageSource::Codex)
        .unwrap();
    assert_eq!(codex.tokens.input.known, Some(10));
    assert_eq!(codex.baseline_reports, 2);
    assert_eq!(codex.invalid_intervals, 1);
    let endpoint = summary
        .streams
        .iter()
        .find(|stream| stream.source == UsageSource::Endpoint)
        .unwrap();
    assert_eq!(endpoint.tokens.input.known, Some(4));
    assert_eq!(endpoint.tokens.input.missing_intervals, 1);
    assert_eq!(endpoint.tokens.output.known, Some(0));
}

#[test]
fn summary_prices_deltas_without_overlapping_cache_or_reasoning() {
    let mut observation = record().observation;
    observation.mode = CounterMode::Delta;
    observation.tokens.input = Some(100);
    observation.tokens.output = Some(10);
    let card = RateCard {
        revision: "v1".into(),
        unit: "credit".into(),
        rates: vec![
            Rate {
                category: TokenCategory::Input,
                micro_units_per_token: 2,
            },
            Rate {
                category: TokenCategory::Output,
                micro_units_per_token: 4,
            },
        ],
    };
    let mut usage = crate::UsageAccumulator::default();
    usage.observe(observation.clone(), Some(&card)).unwrap();
    usage.observe(observation.clone(), Some(&card)).unwrap();
    assert_eq!(
        usage.finish().unwrap().streams[0]
            .estimate
            .as_ref()
            .unwrap()
            .known,
        Some(480)
    );
    let mut invalid = card;
    invalid.rates.push(Rate {
        category: TokenCategory::Reasoning,
        micro_units_per_token: 1,
    });
    observation.tokens.is_reasoning_included_in_output = true;
    let mut usage = crate::UsageAccumulator::default();
    usage.observe(observation, Some(&invalid)).unwrap();
    let summary = usage.finish().unwrap();
    assert!(summary.streams[0].pricing_error.is_some());
    assert_eq!(summary.coverage, UsageCoverage::Partial);
}

#[test]
fn journal_acknowledges_compacts_atomically_and_persists_cursor_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("usage.json");
    let first = record();
    let mut second = first.clone();
    second.sequence = 2;
    let mut third = first.clone();
    third.sequence = 3;

    let mut journal = Journal::open(&path, 4096).unwrap();
    assert!(journal.append(first.owner_id, first.clone()).unwrap());
    assert!(journal.append(first.owner_id, second.clone()).unwrap());
    assert!(journal.append(first.owner_id, third.clone()).unwrap());
    assert_eq!(journal.pending_count(), 3);

    journal.acknowledge(first.session_id, 2).unwrap();
    assert_eq!(journal.acknowledged_sequence(first.session_id), Some(2));
    assert_eq!(journal.compact_acknowledged().unwrap(), 2);
    assert_eq!(journal.compact_acknowledged().unwrap(), 0);
    assert_eq!(journal.pending_count(), 1);
    assert!(journal.acknowledge(first.session_id, 1).is_err());
    drop(journal);

    let mut reopened = Journal::open(&path, 4096).unwrap();
    assert_eq!(reopened.acknowledged_sequence(first.session_id), Some(2));
    let remaining = reopened.records(first.owner_id, first.session_id).unwrap();
    assert_eq!(remaining, vec![third.clone()]);
    assert!(matches!(
        reopened.append(first.owner_id, first.clone()),
        Err(UsageError::Conflict)
    ));
    let mut fourth = first.clone();
    fourth.sequence = 4;
    assert!(reopened.append(first.owner_id, fourth.clone()).unwrap());
    assert_eq!(
        reopened
            .acknowledge_and_compact(&[(first.session_id, 4)])
            .unwrap(),
        2
    );
    assert_eq!(reopened.pending_count(), 0);
}

#[test]
fn journal_compacts_acknowledged_prefix_before_applying_full_policy() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("usage.json");
    let mut first = record();
    first.observation.scope_id = "a".repeat(380);
    let mut second = first.clone();
    second.sequence = 2;
    second.observation.scope_id = "b".repeat(380);

    let mut journal = Journal::open(&path, 1024).unwrap();
    journal.append(first.owner_id, first.clone()).unwrap();
    journal.acknowledge(first.session_id, 1).unwrap();
    // Without compacting the acknowledged first record, second would exceed 1024 bytes.
    assert!(journal.append(first.owner_id, second.clone()).unwrap());
    let records = journal.records(first.owner_id, first.session_id).unwrap();
    assert_eq!(records, vec![second]);
}

#[test]
fn journal_drop_oldest_policy_evicts_and_tracks_dropped_count_across_restart() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("usage.json");
    let mut first = record();
    first.observation.scope_id = "a".repeat(300);
    let mut second = first.clone();
    second.sequence = 2;
    second.observation.scope_id = "b".repeat(300);

    let mut journal =
        Journal::open_with_policy(&path, 1024, FullJournalPolicy::DropOldest).unwrap();
    journal.append(first.owner_id, first.clone()).unwrap();
    assert_eq!(journal.dropped_records(), 0);
    journal.append(first.owner_id, second.clone()).unwrap();
    assert_eq!(journal.dropped_records(), 1);
    assert_eq!(
        journal.records(first.owner_id, first.session_id).unwrap(),
        vec![second.clone()]
    );

    // A single record exceeding capacity is still rejected without losing existing records.
    let mut huge = first.clone();
    huge.sequence = 3;
    huge.observation.scope_id = "z".repeat(512);
    huge.observation.epoch = "e".repeat(512);
    assert!(matches!(
        journal.append(first.owner_id, huge),
        Err(UsageError::Full)
    ));
    assert_eq!(
        journal.records(first.owner_id, first.session_id).unwrap(),
        vec![second.clone()]
    );
    drop(journal);

    let reopened = Journal::open_with_policy(&path, 1024, FullJournalPolicy::DropOldest).unwrap();
    assert_eq!(reopened.dropped_records(), 1);
    assert_eq!(
        reopened.records(first.owner_id, first.session_id).unwrap(),
        vec![second]
    );
}

#[test]
fn journal_loads_legacy_array_format() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("usage.json");
    let first = record();
    std::fs::write(&path, serde_json::to_vec(&vec![first.clone()]).unwrap()).unwrap();
    let journal = Journal::open(&path, 4096).unwrap();
    assert_eq!(
        journal.records(first.owner_id, first.session_id).unwrap(),
        vec![first]
    );
    assert_eq!(journal.dropped_records(), 0);
}

#[test]
fn summary_coverage_distinguishes_unavailable_observed_and_partial() {
    let empty = crate::UsageAccumulator::default().finish().unwrap();
    assert!(!empty.has_observations);
    assert_eq!(empty.coverage, UsageCoverage::Unavailable);

    let mut acc = crate::UsageAccumulator::default();
    let mut ag = record().observation;
    ag.source = UsageSource::Antigravity;
    ag.is_final = true;
    ag.tokens.input = Some(120);
    ag.tokens.output = Some(40);
    acc.observe(ag, None).unwrap();
    let observed = acc.finish().unwrap();
    assert!(observed.has_observations);
    assert_eq!(observed.coverage, UsageCoverage::Observed);
    assert_eq!(observed.final_scope_totals.len(), 1);
    assert_eq!(observed.final_scope_totals[0].tokens.input.known, Some(120));

    let truncated = observed.with_truncated(true);
    assert_eq!(truncated.coverage, UsageCoverage::Partial);

    let mut missing = crate::UsageAccumulator::default();
    let mut partial_obs = record().observation;
    partial_obs.source = UsageSource::Antigravity;
    partial_obs.is_final = true;
    partial_obs.tokens.input = Some(50);
    partial_obs.tokens.output = None;
    missing.observe(partial_obs, None).unwrap();
    let partial = missing.finish().unwrap();
    assert!(partial.has_observations);
    assert_eq!(partial.coverage, UsageCoverage::Partial);
}

#[test]
fn usage_accumulator_folds_final_acp_observations_into_final_scope_totals() {
    use gatehouse_wire::{CounterMode, TokenCounts, UsageObservation, UsageSource};

    let mut accumulator = crate::UsageAccumulator::default();
    accumulator
        .observe(
            UsageObservation {
                source: UsageSource::Acp,
                scope_id: "turn-acp-1".into(),
                epoch: "acp-session-1".into(),
                mode: CounterMode::Cumulative,
                is_final: true,
                tokens: TokenCounts {
                    input: Some(250),
                    output: Some(80),
                    ..TokenCounts::default()
                },
            },
            None,
        )
        .unwrap();
    let summary = accumulator.finish().unwrap();
    let total = summary
        .final_scope_totals
        .iter()
        .find(|entry| entry.source == UsageSource::Acp)
        .expect("ACP final scope total present");
    assert_eq!(total.scopes, 1);
    assert_eq!(total.tokens.input.known, Some(250));
    assert_eq!(total.tokens.output.known, Some(80));
}
