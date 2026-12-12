use super::attribution::{is_in_range, session_created_ms};
use gatehouse_wire::{EventEnvelope, HarnessEvent};
use mochiba_state::{Gatehouse, ServerError, SessionRecord};
use orch_usage::{RateCard, UsageAccumulator, UsageSummary};

pub(super) struct SessionScan {
    pub summary: UsageSummary,
    pub model: Option<String>,
    pub is_in_window: bool,
    pub is_truncated: bool,
}

pub(super) async fn scan_session_events(
    server: &Gatehouse,
    session: &SessionRecord,
    since: Option<u64>,
    until: Option<u64>,
    card: Option<&RateCard>,
) -> Result<SessionScan, ServerError> {
    let prefix = format!("{}-", session.id);
    let mut cursor = None;
    let mut accumulator = UsageAccumulator::default();
    let mut latest_model = None;
    let mut saw_any_event = false;
    let mut saw_in_window = false;
    let mut is_truncated = false;
    for index in 0..100 {
        let page = server
            .store
            .list_prefix("session_events", &prefix, cursor.as_deref(), 100)
            .await?;
        for document in page.documents {
            let event: EventEnvelope =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            if event.session_id != session.id {
                return Err(ServerError::Unavailable);
            }
            saw_any_event = true;
            let in_window = is_in_range(event.emitted_at_unix_ms, since, until);
            if in_window {
                saw_in_window = true;
            }
            match event.event {
                HarnessEvent::ModelChanged { model } => latest_model = Some(model),
                HarnessEvent::UsageObserved { observation, .. } if in_window => accumulator
                    .observe(observation, card)
                    .map_err(|_| ServerError::Unavailable)?,
                _ => {}
            }
        }
        cursor = page.next;
        if cursor.is_none() {
            break;
        }
        is_truncated = index == 99;
    }
    let is_in_window = if since.is_none() && until.is_none() {
        true
    } else if saw_any_event {
        saw_in_window
    } else {
        session_created_ms(session.id).is_some_and(|ts| is_in_range(ts, since, until))
    };
    let summary = accumulator
        .finish()
        .map_err(|_| ServerError::Unavailable)?
        .with_truncated(is_truncated);
    Ok(SessionScan {
        summary,
        model: latest_model,
        is_in_window,
        is_truncated,
    })
}
