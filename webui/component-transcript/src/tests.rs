use crate::presentation::{Block, blocks, current_status};
use gatehouse_wire::{EventEnvelope, HarnessEvent, SessionId, SessionStatus, TurnId};

#[test]
fn failed_turn_replaces_historical_running_and_repeated_summary() {
    let session = SessionId::new();
    let turn = TurnId::new();
    let events: Vec<_> = [
        HarnessEvent::Status {
            status: SessionStatus::Running,
        },
        HarnessEvent::TextDelta {
            turn_id: turn,
            text: "OAuth refresh failed".into(),
        },
        HarnessEvent::TurnCompleted {
            turn_id: turn,
            is_success: false,
            summary: Some("OAuth refresh failed".into()),
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(index, event)| EventEnvelope {
        session_id: session,
        sequence: index as u64 + 1,
        emitted_at_unix_ms: 1,
        event,
    })
    .collect();
    assert_eq!(current_status(&events), Some("Last turn failed"));
    assert!(matches!(
        blocks(&events, false).last(),
        Some(Block::Event(HarnessEvent::TurnCompleted {
            summary: None,
            is_success: false,
            ..
        }))
    ));
    let mut next = events.clone();
    next.push(EventEnvelope {
        session_id: session,
        sequence: 4,
        emitted_at_unix_ms: 2,
        event: HarnessEvent::Status {
            status: SessionStatus::Running,
        },
    });
    assert_eq!(current_status(&next), Some("Running"));
}

#[test]
fn tool_completion_updates_one_readable_activity() {
    let session = SessionId::new();
    let turn = TurnId::new();
    let events: Vec<_> = [
        HarnessEvent::ToolStarted {
            turn_id: turn,
            tool_id: "tool-123".into(),
            name: "Read file".into(),
            summary: Some("src/main.rs".into()),
        },
        HarnessEvent::TextDelta {
            turn_id: turn,
            text: "Reviewing the entry point.".into(),
        },
        HarnessEvent::ToolCompleted {
            turn_id: turn,
            tool_id: "tool-123".into(),
            is_success: false,
            output: Some("Permission denied".into()),
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(index, event)| EventEnvelope {
        session_id: session,
        sequence: index as u64 + 1,
        emitted_at_unix_ms: 1,
        event,
    })
    .collect();
    let rendered = blocks(&events, false);
    assert_eq!(rendered.len(), 2);
    assert!(
        matches!(&rendered[0],Block::Tool{name,is_success:Some(false),output:Some(output),..} if name=="Read file" && output=="Permission denied")
    );
}

#[test]
fn planning_response_is_distinct_from_later_turns_and_native_cards_win() {
    let turn = TurnId::new();
    let next = TurnId::new();
    let session = SessionId::new();
    let events: Vec<_> = [
        HarnessEvent::PlanModeChanged { enabled: true },
        HarnessEvent::TextDelta {
            turn_id: turn,
            text: "First, run tests.".into(),
        },
        HarnessEvent::TurnCompleted {
            turn_id: turn,
            is_success: true,
            summary: None,
        },
        HarnessEvent::PlanModeChanged { enabled: false },
        HarnessEvent::TextDelta {
            turn_id: next,
            text: "Working".into(),
        },
    ]
    .into_iter()
    .enumerate()
    .map(|(i, event)| EventEnvelope {
        session_id: session,
        sequence: i as u64 + 1,
        emitted_at_unix_ms: 1,
        event,
    })
    .collect();
    assert_eq!(crate::presentation::planning_turns(&events), [turn].into());
    assert!(
        matches!(blocks(&events[1..3],true).first(),Some(Block::Plan(text)) if text=="First, run tests.")
    );
    let mut native = events[1..3].to_vec();
    native.insert(
        1,
        EventEnvelope {
            session_id: session,
            sequence: 3,
            emitted_at_unix_ms: 1,
            event: HarnessEvent::PlanProposed {
                turn_id: turn,
                text: "Native plan".into(),
            },
        },
    );
    let rendered = blocks(&native, true);
    assert!(matches!(rendered.first(), Some(Block::Text(_))));
    assert_eq!(
        rendered
            .iter()
            .filter(|block| matches!(block, Block::Plan(_)))
            .count(),
        1
    );
}

#[test]
fn network_prompt_events_group_in_turn_and_hold_waiting_status_until_all_resolved() {
    use gatehouse_wire::{NetworkPromptOutcome, RequestId, ServiceProtocol};

    let session = SessionId::new();
    let turn = TurnId::new();
    let first = RequestId::new();
    let second = RequestId::new();

    let requested = HarnessEvent::NetworkPromptRequested {
        request_id: first,
        turn_id: Some(turn),
        host: "registry.npmjs.org".into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        resolved_addresses: vec!["104.16.25.34".into()],
        policy_id: "policy-prompt".into(),
        policy_revision: 1,
        policy_label: Some("Prompted egress".into()),
        expires_at_unix_ms: 61_000,
        method: None,
        path: None,
        git_host_alias: None,
    };
    let resolved = HarnessEvent::NetworkPromptResolved {
        request_id: first,
        turn_id: Some(turn),
        host: "registry.npmjs.org".into(),
        port: 443,
        protocol: ServiceProtocol::Https,
        decision: NetworkPromptOutcome::AllowSession,
    };
    assert_eq!(crate::event_turn(&requested), Some(turn));
    assert_eq!(crate::event_turn(&resolved), Some(turn));

    let mut events = vec![
        EventEnvelope {
            session_id: session,
            sequence: 1,
            emitted_at_unix_ms: 1,
            event: HarnessEvent::Status {
                status: SessionStatus::Running,
            },
        },
        EventEnvelope {
            session_id: session,
            sequence: 2,
            emitted_at_unix_ms: 2,
            event: requested,
        },
        EventEnvelope {
            session_id: session,
            sequence: 3,
            emitted_at_unix_ms: 3,
            event: HarnessEvent::NetworkPromptRequested {
                request_id: second,
                turn_id: Some(turn),
                host: "crates.io".into(),
                port: 443,
                protocol: ServiceProtocol::Https,
                resolved_addresses: vec!["13.224.2.1".into()],
                policy_id: "policy-prompt".into(),
                policy_revision: 1,
                policy_label: Some("Prompted egress".into()),
                expires_at_unix_ms: 62_000,
                method: None,
                path: None,
                git_host_alias: None,
            },
        },
    ];
    assert_eq!(current_status(&events), Some("Waiting for approval"));

    // Resolving one of two prompts keeps "Waiting for approval".
    events.push(EventEnvelope {
        session_id: session,
        sequence: 4,
        emitted_at_unix_ms: 4,
        event: resolved,
    });
    assert_eq!(current_status(&events), Some("Waiting for approval"));

    // Resolving the second returns status cleanly to "Running".
    events.push(EventEnvelope {
        session_id: session,
        sequence: 5,
        emitted_at_unix_ms: 5,
        event: HarnessEvent::NetworkPromptResolved {
            request_id: second,
            turn_id: Some(turn),
            host: "crates.io".into(),
            port: 443,
            protocol: ServiceProtocol::Https,
            decision: NetworkPromptOutcome::Deny,
        },
    });
    assert_eq!(current_status(&events), Some("Running"));
}

fn voice_envelope(session: SessionId, sequence: u64, event: HarnessEvent) -> EventEnvelope {
    EventEnvelope {
        session_id: session,
        sequence,
        emitted_at_unix_ms: sequence,
        event,
    }
}

#[test]
fn completed_outcome_combines_text_and_plan_or_uses_summary_fallback() {
    use crate::voice_reply::latest_outcome;
    use mochiba_webui_provider_workbench::VoiceTurnOutcome;

    let session = SessionId::new();
    let turn = TurnId::new();
    let events = vec![
        voice_envelope(
            session,
            1,
            HarnessEvent::TextDelta {
                turn_id: turn,
                text: "First paragraph.".into(),
            },
        ),
        voice_envelope(
            session,
            2,
            HarnessEvent::PlanProposed {
                turn_id: turn,
                text: "Step one.".into(),
            },
        ),
        voice_envelope(
            session,
            3,
            HarnessEvent::TurnCompleted {
                turn_id: turn,
                is_success: true,
                summary: Some("Ignored recap".into()),
            },
        ),
    ];
    match latest_outcome(&[], &events) {
        Some(VoiceTurnOutcome::Completed(reply)) => {
            assert_eq!(reply.turn_id, turn);
            assert_eq!(reply.sequence, 3);
            assert!(reply.is_success);
            assert_eq!(reply.text, "First paragraph.\n\nStep one.");
        }
        other => panic!("expected completed reply, got {other:?}"),
    }

    let summary_only = vec![voice_envelope(
        session,
        4,
        HarnessEvent::TurnCompleted {
            turn_id: turn,
            is_success: true,
            summary: Some("Summary fallback.".into()),
        },
    )];
    match latest_outcome(&[], &summary_only) {
        Some(VoiceTurnOutcome::Completed(reply)) => assert_eq!(reply.text, "Summary fallback."),
        other => panic!("expected summary fallback, got {other:?}"),
    }
}

#[test]
fn rejected_latest_message_supersedes_prior_completion() {
    use crate::voice_reply::latest_outcome;
    use gatehouse_webui_api::UserMessage;
    use gatehouse_wire::CommandId;
    use mochiba_webui_provider_workbench::VoiceTurnOutcome;

    let session = SessionId::new();
    let done_turn = TurnId::new();
    let rejected_turn = TurnId::new();
    let messages = vec![
        UserMessage {
            sequence: 1,
            command_id: CommandId::new(),
            turn_id: done_turn,
            text: "Hello".into(),
            images: Vec::new(),
            attachments: Vec::new(),
            submitted_at_unix_ms: 1,
            delivery_status: "accepted".into(),
            rejection_reason: None,
        },
        UserMessage {
            sequence: 2,
            command_id: CommandId::new(),
            turn_id: rejected_turn,
            text: "Next".into(),
            images: Vec::new(),
            attachments: Vec::new(),
            submitted_at_unix_ms: 2,
            delivery_status: "rejected".into(),
            rejection_reason: Some("Worker disconnected.".into()),
        },
    ];
    let events = vec![voice_envelope(
        session,
        5,
        HarnessEvent::TurnCompleted {
            turn_id: done_turn,
            is_success: true,
            summary: Some("Done".into()),
        },
    )];
    assert_eq!(
        latest_outcome(&messages, &events),
        Some(VoiceTurnOutcome::Rejected {
            turn_id: rejected_turn,
            reason: "Worker disconnected.".into(),
        })
    );
}

#[test]
fn fatal_error_after_completion_emits_failed_and_ignores_retryable_or_controls() {
    use crate::voice_reply::latest_outcome;
    use mochiba_webui_provider_workbench::VoiceTurnOutcome;

    let session = SessionId::new();
    let turn = TurnId::new();
    let events = vec![
        voice_envelope(
            session,
            1,
            HarnessEvent::TurnCompleted {
                turn_id: turn,
                is_success: true,
                summary: Some("Ok".into()),
            },
        ),
        voice_envelope(
            session,
            2,
            HarnessEvent::Error {
                code: "controls_rejected".into(),
                message: "ignored".into(),
                is_retryable: false,
            },
        ),
        voice_envelope(
            session,
            3,
            HarnessEvent::Error {
                code: "transient".into(),
                message: "retrying".into(),
                is_retryable: true,
            },
        ),
    ];
    assert!(matches!(
        latest_outcome(&[], &events),
        Some(VoiceTurnOutcome::Completed(_))
    ));

    let mut fatal = events;
    fatal.push(voice_envelope(
        session,
        4,
        HarnessEvent::Error {
            code: "runtime_crash".into(),
            message: "Harness exited unexpectedly.".into(),
            is_retryable: false,
        },
    ));
    assert_eq!(
        latest_outcome(&[], &fatal),
        Some(VoiceTurnOutcome::Failed {
            sequence: 4,
            message: "Harness exited unexpectedly.".into(),
        })
    );
}

#[test]
fn message_store_upserts_patches_status_and_tracks_cursor() {
    use crate::delta::{DeltaOutcome, MessageStore, apply_session_item};
    use gatehouse_webui_api::{SessionStreamItem, UserMessage};
    use gatehouse_webui_model::EventTimeline;
    use gatehouse_wire::CommandId;

    let session = SessionId::new();
    let mut timeline = EventTimeline::new(session);
    let mut store = MessageStore::new();
    let mut failure = None;
    let cmd1 = CommandId::new();
    let cmd2 = CommandId::new();
    let turn1 = TurnId::new();
    let turn2 = TurnId::new();

    let msg2 = UserMessage {
        sequence: 2,
        command_id: cmd2,
        turn_id: turn2,
        text: "Second".into(),
        images: Vec::new(),
        attachments: Vec::new(),
        submitted_at_unix_ms: 2,
        delivery_status: "queued".into(),
        rejection_reason: None,
    };
    let msg1 = UserMessage {
        sequence: 1,
        command_id: cmd1,
        turn_id: turn1,
        text: "First".into(),
        images: Vec::new(),
        attachments: Vec::new(),
        submitted_at_unix_ms: 1,
        delivery_status: "accepted".into(),
        rejection_reason: None,
    };
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Message(msg2),
        ),
        DeltaOutcome::Applied
    );
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Message(msg1),
        ),
        DeltaOutcome::Applied
    );
    assert_eq!(store.after(), 2);
    let ordered = store.ordered();
    assert_eq!(ordered.len(), 2);
    assert_eq!(ordered[0].sequence, 1);
    assert_eq!(ordered[1].sequence, 2);

    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::MessageStatus {
                sequence: 2,
                command_id: cmd2,
                delivery_status: "rejected".into(),
                rejection_reason: Some("Quota exceeded".into()),
            },
        ),
        DeltaOutcome::Applied
    );
    assert!(store.is_any_rejected());
    assert_eq!(
        store.ordered()[1].rejection_reason.as_deref(),
        Some("Quota exceeded")
    );

    // Unknown message status triggers paginated catch-up.
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::MessageStatus {
                sequence: 99,
                command_id: CommandId::new(),
                delivery_status: "accepted".into(),
                rejection_reason: None,
            },
        ),
        DeltaOutcome::NeedsCatchup
    );
}

#[test]
fn apply_session_item_handles_timeline_dedup_gap_failure_resync_and_revoked() {
    use crate::delta::{DeltaOutcome, MessageStore, apply_session_item};
    use gatehouse_webui_api::SessionStreamItem;
    use gatehouse_webui_model::EventTimeline;

    let session = SessionId::new();
    let mut timeline = EventTimeline::new(session);
    let mut store = MessageStore::new();
    let mut failure = None;

    // Startup failure status sets startup_failure while timeline is empty.
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Status {
                status: "failed".into(),
                failure_reason: Some("Container exited".into()),
                last_sequence: 0,
                end_status: None,
            },
        ),
        DeltaOutcome::Applied
    );
    assert_eq!(failure.as_deref(), Some("Container exited"));

    let ev1 = voice_envelope(
        session,
        1,
        HarnessEvent::Status {
            status: SessionStatus::Running,
        },
    );
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Event(ev1.clone()),
        ),
        DeltaOutcome::Applied
    );
    // Duplicate sequence is deduplicated cleanly.
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Event(ev1),
        ),
        DeltaOutcome::Applied
    );
    assert_eq!(timeline.events().len(), 1);

    // Sequence gap triggers paginated catch-up.
    let ev3 = voice_envelope(
        session,
        3,
        HarnessEvent::Status {
            status: SessionStatus::Ready,
        },
    );
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Event(ev3),
        ),
        DeltaOutcome::NeedsCatchup
    );

    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Resync,
        ),
        DeltaOutcome::NeedsCatchup
    );
    assert_eq!(
        apply_session_item(
            &mut timeline,
            &mut store,
            &mut failure,
            SessionStreamItem::Revoked,
        ),
        DeltaOutcome::Revoked
    );
}

#[test]
fn virtualize_renders_small_conversations_directly_and_windows_long_conversations() {
    use crate::virtualize::{
        DEFAULT_TURN_HEIGHT_PX, LOAD_EARLIER_STEP, PINNED_RECENT_TURNS, VIRTUALIZE_THRESHOLD,
        compute_window, prefix_height, scroll_anchor_delta,
    };
    use std::collections::BTreeMap;

    let heights = BTreeMap::new();
    let small = compute_window(VIRTUALIZE_THRESHOLD, &heights, 0.0, 900.0, true, 0);
    assert_eq!(small.start, 0);
    assert_eq!(small.end, VIRTUALIZE_THRESHOLD);
    assert_eq!(small.top_spacer_px, 0.0);
    assert_eq!(small.bottom_spacer_px, 0.0);
    assert_eq!(small.hidden_before, 0);
    assert_eq!(small.hidden_after, 0);

    // 200-turn conversation following the tail pins the most recent 24 turns.
    let mut mixed = BTreeMap::new();
    mixed.insert(0, 300.0);
    mixed.insert(1, 220.0);
    let tail = compute_window(200, &mixed, 20_000.0, 900.0, true, 0);
    assert_eq!(tail.start, 200 - PINNED_RECENT_TURNS);
    assert_eq!(tail.end, 200);
    assert_eq!(tail.hidden_before, 200 - PINNED_RECENT_TURNS);
    assert_eq!(tail.hidden_after, 0);
    assert_eq!(tail.bottom_spacer_px, 0.0);
    let expected_top = 300.0 + 220.0 + (174.0 * DEFAULT_TURN_HEIGHT_PX);
    assert!((tail.top_spacer_px - expected_top).abs() < 0.01);

    // Scrolling up shifts the rendered window around the viewport and populates bottom spacer.
    let scrolled = compute_window(200, &mixed, 9_000.0, 720.0, false, 0);
    assert!(scrolled.start > 0);
    assert!(scrolled.end < 200);
    assert!(scrolled.top_spacer_px > 0.0);
    assert!(scrolled.bottom_spacer_px > 0.0);
    assert_eq!(scrolled.hidden_before, scrolled.start);
    assert_eq!(scrolled.hidden_after, 200 - scrolled.end);

    // Clicking "Load earlier turns" expands earlier turns above the window.
    let expanded = compute_window(200, &mixed, 9_000.0, 720.0, false, LOAD_EARLIER_STEP);
    assert!(expanded.start < scrolled.start);
    assert_eq!(
        scrolled.start - expanded.start,
        LOAD_EARLIER_STEP.min(scrolled.start)
    );

    // Scroll-anchor delta compensates height growth above viewport only when not following.
    let prev = prefix_height(50, &mixed);
    mixed.insert(10, 420.0);
    let next = prefix_height(50, &mixed);
    assert!((scroll_anchor_delta(prev, next, false) - 240.0).abs() < 0.01);
    assert_eq!(scroll_anchor_delta(prev, next, true), 0.0);
}

#[test]
fn tool_groups_keep_single_tool_standalone_and_collapse_bounded_consecutive_runs() {
    use crate::tool_groups::{
        DisplayBlock, TOOL_GROUP_PAGE_SIZE, TOOL_OUTPUT_PREVIEW_BYTES, group_blocks,
        truncate_output_preview,
    };

    let make_tool = |idx: usize, is_success: Option<bool>| Block::Tool {
        id: format!("tool-{idx}"),
        name: format!("Cmd {idx}"),
        summary: Some(format!("step {idx}")),
        output: Some("ok".into()),
        is_success,
    };

    // Isolated tool stays standalone so existing selectors remain unchanged.
    let single = group_blocks(vec![
        Block::Text("intro".into()),
        make_tool(1, Some(true)),
        Block::Text("outro".into()),
    ]);
    assert_eq!(single.len(), 3);
    assert!(matches!(single[1], DisplayBlock::Tool(_)));

    // Consecutive succeeded tools collapse into a closed ToolGroup.
    let collapsed = group_blocks(vec![make_tool(1, Some(true)), make_tool(2, Some(true))]);
    assert_eq!(collapsed.len(), 1);
    let DisplayBlock::ToolGroup(group) = &collapsed[0] else {
        panic!("expected ToolGroup");
    };
    assert!(!group.is_auto_open());
    assert_eq!(group.summary_label(), "2 tool calls");

    // 105 consecutive tools with one running and one failed auto-open and bound visible page to 20.
    let mut many = (0..105)
        .map(|i| make_tool(i, Some(true)))
        .collect::<Vec<_>>();
    many[3] = make_tool(3, Some(false));
    many[7] = make_tool(7, None);
    let grouped = group_blocks(many);
    let DisplayBlock::ToolGroup(big) = &grouped[0] else {
        panic!("expected ToolGroup");
    };
    assert!(big.is_auto_open());
    assert_eq!(big.summary_label(), "105 tool calls (1 running, 1 failed)");
    let (visible, hidden) = big.visible_indices(TOOL_GROUP_PAGE_SIZE);
    assert_eq!(visible.len(), TOOL_GROUP_PAGE_SIZE);
    assert_eq!(hidden, 85);
    assert!(visible.contains(&3));
    assert!(visible.contains(&7));
    assert!(visible.contains(&104));

    // Output preview truncates cleanly on UTF-8 boundary at 16 KiB.
    let long_output = "é".repeat(TOOL_OUTPUT_PREVIEW_BYTES);
    let (preview, truncated) = truncate_output_preview(&long_output, TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(truncated);
    assert!(preview.len() <= TOOL_OUTPUT_PREVIEW_BYTES);
    assert_eq!(
        truncate_output_preview("short", TOOL_OUTPUT_PREVIEW_BYTES),
        ("short", false)
    );
}

#[test]
fn load_earlier_before_scroll_metrics_stays_tail_anchored_and_store_skips_unchanged_replace() {
    use crate::delta::MessageStore;
    use crate::virtualize::{
        LOAD_EARLIER_STEP, PINNED_RECENT_TURNS, compute_window, plan_load_earlier,
    };
    use gatehouse_webui_api::UserMessage;
    use gatehouse_wire::{CommandId, TurnId};
    use std::collections::BTreeMap;

    // Clicking "Load earlier turns" before any scroll event stays tail-anchored.
    let (following, expanded, metrics) = plan_load_earlier((0.0, 720.0), None, true, 0);
    assert!(following);
    assert_eq!(expanded, LOAD_EARLIER_STEP);
    assert!((metrics.0 - 0.0).abs() < f64::EPSILON);
    let range = compute_window(
        100,
        &BTreeMap::new(),
        metrics.0,
        metrics.1,
        following,
        expanded,
    );
    assert_eq!(range.start, 100 - (PINNED_RECENT_TURNS + LOAD_EARLIER_STEP));
    assert_eq!(range.end, 100);

    // When live DOM scroll_top is non-zero, load_earlier switches to free-scroll with DOM metrics.
    let (following2, expanded2, metrics2) =
        plan_load_earlier((0.0, 720.0), Some((3_600.0, 600.0)), true, 0);
    assert!(!following2);
    assert_eq!(expanded2, LOAD_EARLIER_STEP);
    assert!((metrics2.0 - 3_600.0).abs() < f64::EPSILON);

    // MessageStore::replace_all returns false when contents are unchanged.
    let msg = UserMessage {
        sequence: 1,
        command_id: CommandId::new(),
        turn_id: TurnId::new(),
        text: "same".into(),
        images: Vec::new(),
        attachments: Vec::new(),
        submitted_at_unix_ms: 1_000,
        delivery_status: "accepted".into(),
        rejection_reason: None,
    };
    let mut store = MessageStore::new();
    assert!(store.replace_all(vec![msg.clone()]));
    assert!(store.is_equal_items(std::slice::from_ref(&msg)));
    assert!(!store.replace_all(vec![msg]));
}

#[test]
fn turn_diff_summary_aggregates_stats_ranks_top_paths_and_marks_partial() {
    use crate::turn_changes::TurnDiffSummary;
    use gatehouse_wire::GitFileStat;

    assert!(TurnDiffSummary::from_git_result(Vec::new(), false, Vec::new()).is_none());

    let paths = vec![
        "src/a.rs".into(),
        "src/b.rs".into(),
        "src/c.rs".into(),
        "src/d.rs".into(),
    ];
    let stats = vec![
        GitFileStat {
            path: "src/a.rs".into(),
            added: 2,
            removed: 1,
            is_binary: false,
        },
        GitFileStat {
            path: "src/b.rs".into(),
            added: 20,
            removed: 5,
            is_binary: false,
        },
        GitFileStat {
            path: "src/c.rs".into(),
            added: 10,
            removed: 2,
            is_binary: false,
        },
    ];
    let summary = TurnDiffSummary::from_git_result(paths, false, stats).expect("non-empty summary");
    assert_eq!(summary.total_added, 32);
    assert_eq!(summary.total_removed, 8);
    assert!(summary.is_stats_partial);
    let (top, overflow) = summary.top_paths();
    assert_eq!(top, vec!["src/b.rs", "src/c.rs", "src/a.rs"]);
    assert_eq!(overflow, 1);

    let legacy =
        TurnDiffSummary::from_git_result(vec!["README.md".into()], false, Vec::new()).unwrap();
    assert!(!legacy.is_stats_partial);
    assert_eq!(legacy.total_added, 0);
    assert_eq!(legacy.total_removed, 0);

    let truncated =
        TurnDiffSummary::from_git_result(vec!["README.md".into()], true, Vec::new()).unwrap();
    assert!(truncated.is_stats_partial);
}

#[test]
fn turn_diff_queue_prioritizes_manual_orders_newest_first_caps_12_and_respects_403() {
    use crate::turn_changes::{
        MAX_AUTO_FETCH_TURNS, TurnDiffState, is_within_auto_fetch_window, next_turn_to_fetch,
    };
    use gatehouse_webui_api::TurnCheckpoint;
    use std::collections::{BTreeMap, VecDeque};

    let session = SessionId::new();
    let mut checkpoints = BTreeMap::new();
    for seq in 1..=15_u64 {
        checkpoints.insert(
            seq,
            TurnCheckpoint {
                session_id: session,
                turn_id: TurnId::new(),
                sequence: seq,
                created_at_unix_ms: seq * 1_000,
                has_workspace_changeset: seq != 14,
                prior: None,
            },
        );
    }

    assert!(is_within_auto_fetch_window(&checkpoints, 15));
    assert!(!is_within_auto_fetch_window(&checkpoints, 14));
    assert!(!is_within_auto_fetch_window(&checkpoints, 1));

    let mut cache = BTreeMap::new();
    let mut manual = VecDeque::from([1_u64]);

    // 403 suppression immediately stops all scheduling without consuming manual items.
    assert_eq!(
        next_turn_to_fetch(&checkpoints, &cache, &mut manual, true),
        None
    );

    // Manual click on older turn #1 is served ahead of newest auto-fetch turns.
    assert_eq!(
        next_turn_to_fetch(&checkpoints, &cache, &mut manual, false),
        Some(1)
    );
    cache.insert(1, TurnDiffState::Empty);

    // Next comes newest-first across the 12-turn auto-fetch window (skipping #14 without changeset).
    let mut auto_order = Vec::new();
    while let Some(seq) = next_turn_to_fetch(&checkpoints, &cache, &mut manual, false) {
        auto_order.push(seq);
        cache.insert(seq, TurnDiffState::Unavailable);
    }
    assert_eq!(auto_order.len(), MAX_AUTO_FETCH_TURNS);
    assert_eq!(auto_order[0], 15);
    assert_eq!(auto_order[1], 13);
    assert!(!auto_order.contains(&2));
}

#[test]
fn checkpoint_cursor_advances_past_many_pages_and_tracks_latest_item() {
    use crate::turn_changes::advance_checkpoint_cursor;
    use gatehouse_webui_api::TurnCheckpoint;

    let session = SessionId::new();
    let mut cursor = 0_u64;
    // Simulate 12 pages (1,200 events) with empty streaming-delta windows and late checkpoints.
    for page in 1..=12_u64 {
        let next = Some(page * 100);
        let (updated, has_more) = advance_checkpoint_cursor(cursor, next, &[]);
        assert!(has_more);
        assert_eq!(updated, page * 100);
        cursor = updated;
    }
    let tail_items = vec![TurnCheckpoint {
        session_id: session,
        turn_id: TurnId::new(),
        sequence: 1_245,
        created_at_unix_ms: 1_245_000,
        has_workspace_changeset: true,
        prior: None,
    }];
    let (final_cursor, has_more) = advance_checkpoint_cursor(cursor, None, &tail_items);
    assert!(!has_more);
    assert_eq!(final_cursor, 1_245);
    // A stalled non-advancing page.next stops cleanly without looping.
    assert_eq!(
        advance_checkpoint_cursor(1_245, Some(1_245), &[]),
        (1_245, false)
    );
}
