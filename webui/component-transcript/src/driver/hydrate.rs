use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, SessionStreamItem};
use gatehouse_webui_model::{EventTimeline, TimelineError};
use gatehouse_wire::SessionId;
use mochiba_webui_provider_workbench::polling::PollGate;

use crate::delta::{DEFAULT_STARTUP_FAILURE, DeltaOutcome, MessageStore};

const EVENT_PAGE_SIZE: usize = 100;
const TIMELINE_CAP: usize = 20_000;

/// Applies a single SSE frame while mutating only the signal actually changed.
pub(super) fn apply_delta(
    mut timeline: Signal<EventTimeline>,
    mut messages: Signal<MessageStore>,
    mut startup_failure: Signal<Option<String>>,
    item: SessionStreamItem,
) -> DeltaOutcome {
    match item {
        SessionStreamItem::Event(envelope) => match timeline.write().ingest(vec![envelope]) {
            Ok(()) => DeltaOutcome::Applied,
            Err(TimelineError::Gap) => DeltaOutcome::NeedsCatchup,
            Err(err) => DeltaOutcome::Error(err.to_string()),
        },
        SessionStreamItem::Message(message) => {
            if !messages.peek().is_unchanged_message(&message) {
                messages.write().upsert(message);
            }
            DeltaOutcome::Applied
        }
        SessionStreamItem::MessageStatus {
            sequence,
            command_id,
            delivery_status,
            rejection_reason,
        } => {
            if messages.write().apply_status(
                sequence,
                command_id,
                delivery_status,
                rejection_reason,
            ) {
                DeltaOutcome::Applied
            } else {
                DeltaOutcome::NeedsCatchup
            }
        }
        SessionStreamItem::Status {
            status,
            failure_reason,
            ..
        } => {
            if status == "failed"
                && timeline.peek().events().is_empty()
                && startup_failure.peek().is_none()
            {
                startup_failure.set(Some(
                    failure_reason.unwrap_or_else(|| DEFAULT_STARTUP_FAILURE.to_owned()),
                ));
            }
            DeltaOutcome::Applied
        }
        SessionStreamItem::Resync => DeltaOutcome::NeedsCatchup,
        SessionStreamItem::Revoked => DeltaOutcome::Revoked,
    }
}

/// Performs multi-page REST hydration of events, startup failure status, and user messages.
pub(super) async fn hydrate_session(
    client: &Client,
    gate: PollGate,
    session: SessionId,
    mut timeline: Signal<EventTimeline>,
    mut messages: Signal<MessageStore>,
    mut error: Signal<String>,
    mut startup_failure: Signal<Option<String>>,
) -> Result<(), ApiError> {
    loop {
        gate.wait(Some(session)).await;
        client.await_hold().await;
        let after = timeline.peek().after();
        let events = client.events(session, after).await?;
        let count = events.len();
        if count > 0 {
            match timeline.write().ingest(events) {
                Ok(()) => clear_error(error),
                Err(err) => {
                    error.set(err.to_string());
                    break;
                }
            }
        } else {
            clear_error(error);
        }
        if count < EVENT_PAGE_SIZE || timeline.peek().events().len() >= TIMELINE_CAP {
            break;
        }
    }

    if timeline.peek().events().is_empty() && startup_failure.peek().is_none() {
        match client.session(session).await {
            Ok(record) if record.value.status == "failed" => startup_failure.set(Some(
                record
                    .value
                    .failure_reason
                    .unwrap_or_else(|| DEFAULT_STARTUP_FAILURE.to_owned()),
            )),
            Err(failure) => gate.failed(Some(session), failure),
            _ => {}
        }
    }

    let mut page = None;
    let mut rows = Vec::new();
    loop {
        gate.wait(Some(session)).await;
        client.await_hold().await;
        let result = client.messages(session, page).await?;
        rows.extend(result.items);
        page = result.next;
        if page.is_none() {
            if !messages.peek().is_equal_items(&rows) {
                messages.write().replace_all(rows);
            }
            break;
        }
    }
    Ok(())
}

pub(super) fn clear_error(mut error: Signal<String>) {
    if !error.peek().is_empty() {
        error.set(String::new());
    }
}
