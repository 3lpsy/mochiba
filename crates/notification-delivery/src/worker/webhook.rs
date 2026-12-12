use super::deliver::Delivery;
use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, EventEnvelope, HarnessEvent, NotificationEvent, NotificationRule, SessionNotification,
};
use mochiba_state::{Gatehouse, ServerError, service::change};

pub(super) async fn enqueue_webhooks(
    server: &Gatehouse,
    owner: ActorId,
    event: &EventEnvelope,
) -> Result<Vec<Change>, ServerError> {
    let kind = match &event.event {
        HarnessEvent::ApprovalRequested { .. } | HarnessEvent::NetworkPromptRequested { .. } => {
            NotificationEvent::Approval
        }
        HarnessEvent::UserInputRequested { .. } => NotificationEvent::InputRequested,
        HarnessEvent::TurnCompleted {
            is_success: true, ..
        } => NotificationEvent::TurnCompleted,
        HarnessEvent::TurnCompleted {
            is_success: false, ..
        } => NotificationEvent::TurnFailed,
        _ => return Ok(Vec::new()),
    };
    let Some(settings) = server
        .store
        .get("notification_rules", &owner.to_string())
        .await?
    else {
        return Ok(Vec::new());
    };
    let rules: Vec<NotificationRule> =
        serde_json::from_value(settings.value).map_err(|_| ServerError::Unavailable)?;
    let event = SessionNotification {
        event: kind,
        session_id: event.session_id,
        sequence: event.sequence,
    };
    rules
        .into_iter()
        .enumerate()
        .filter(|(_, rule)| rule.events.contains(&kind))
        .map(|(index, rule)| {
            let id = format!("{}-{:020}-{index}", event.session_id, event.sequence);
            change(
                "notification_outbox",
                &id,
                None,
                &Delivery {
                    owner,
                    event,
                    destination: rule.destination,
                    revision: settings.revision,
                    attempts: 0,
                    retry_at: 0,
                },
            )
        })
        .collect()
}
