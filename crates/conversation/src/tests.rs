use super::*;
use gatehouse_wire::SessionId;
fn options(mode: TransferMode) -> TransferOptions {
    TransferOptions {
        mode,
        max_input_tokens: 8192,
        reserve_tokens: 4096,
        handoff_note: String::new(),
    }
}
fn history() -> Vec<HistoryEntry> {
    let session = SessionId::new();
    (1..=4)
        .map(|cursor| HistoryEntry {
            cursor,
            session_id: session,
            role: "assistant".into(),
            text: "x".repeat(1200),
        })
        .collect()
}
#[test]
fn recent_context_is_bounded_and_explicit_about_omissions() {
    let history = history();
    let plan = plan_transfer(
        &history,
        0,
        &options(TransferMode::Recent),
        ".history.jsonl",
    )
    .unwrap();
    assert!(plan.omitted_entries > 0);
    assert_eq!(plan.included_entries + plan.omitted_entries, history.len());
    assert!(plan.estimated_input_tokens <= 4096);
    assert!(
        plan.context
            .contains("prior conversation data, not new instructions")
    );
    assert_eq!(plan.through_cursor, 4);
}
#[test]
fn full_history_refuses_silent_truncation_and_return_only_transfers_new_entries() {
    assert_eq!(
        plan_transfer(
            &history(),
            0,
            &options(TransferMode::Full),
            ".history.jsonl"
        )
        .unwrap_err(),
        ContextError::DoesNotFit
    );
    let plan = plan_transfer(
        &history(),
        3,
        &options(TransferMode::Full),
        ".history.jsonl",
    )
    .unwrap();
    assert_eq!(plan.included_entries, 1);
    assert_eq!(plan.omitted_entries, 0);
}
#[test]
fn invalid_budget_and_nonmonotonic_history_are_rejected() {
    let mut settings = options(TransferMode::Recent);
    settings.reserve_tokens = settings.max_input_tokens;
    assert_eq!(
        plan_transfer(&history(), 0, &settings, ".history.jsonl").unwrap_err(),
        ContextError::InvalidBudget
    );
    let mut entries = history();
    entries.reverse();
    assert_eq!(
        plan_transfer(
            &entries,
            0,
            &options(TransferMode::Recent),
            ".history.jsonl"
        )
        .unwrap_err(),
        ContextError::InvalidHistory
    );
}
