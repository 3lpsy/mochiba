use super::web_push::WebPushDelivery;
use gatehouse_store::Change;
use gatehouse_wire::{
    ActorId, EventEnvelope, HarnessEvent, MAX_PUSH_SUBSCRIPTIONS_PER_USER, SessionStatus,
    WebPushEventKind,
};
use mochiba_state::{Gatehouse, ServerError, service::change};
use notifications::{WebPushService, WebPushSubscriptionRecord, validate_vapid_subject};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub(super) fn load_web_push_from_env(
    data_dir: &Path,
    browser_origin: Option<&str>,
) -> Result<Option<Arc<WebPushService>>, ServerError> {
    let flag = match std::env::var_os("MOCHIBA_WEB_PUSH") {
        Some(raw) => Some(raw.into_string().map_err(|_| ServerError::Invalid)?),
        None => None,
    };
    let key_file = match std::env::var_os("MOCHIBA_VAPID_KEY_FILE") {
        Some(raw) if raw.is_empty() => return Err(ServerError::Invalid),
        Some(raw) => Some(PathBuf::from(raw)),
        None => None,
    };
    let subject = match std::env::var_os("MOCHIBA_VAPID_SUBJECT") {
        Some(raw) => Some(raw.into_string().map_err(|_| ServerError::Invalid)?),
        None => None,
    };
    load_web_push_with_config(
        data_dir,
        browser_origin,
        flag.as_deref(),
        key_file.as_deref(),
        subject.as_deref(),
    )
}

pub(super) fn load_web_push_with_config(
    data_dir: &Path,
    browser_origin: Option<&str>,
    enabled_flag: Option<&str>,
    key_file: Option<&Path>,
    subject_env: Option<&str>,
) -> Result<Option<Arc<WebPushService>>, ServerError> {
    if let Some(value) = enabled_flag {
        match value {
            "false" | "0" => return Ok(None),
            "true" | "1" => {}
            _ => return Err(ServerError::Invalid),
        }
    }
    let key_path = match key_file {
        Some(path) if path.as_os_str().is_empty() => return Err(ServerError::Invalid),
        Some(path) => path.to_path_buf(),
        None => data_dir.join("vapid.key"),
    };
    let subject = match subject_env {
        Some(text) => {
            validate_vapid_subject(text).map_err(|_| ServerError::Invalid)?;
            text.to_owned()
        }
        None => browser_origin
            .filter(|origin| {
                origin.starts_with("https://") && validate_vapid_subject(origin).is_ok()
            })
            .map_or_else(
                || "mailto:gatehouse@localhost".to_owned(),
                ToOwned::to_owned,
            ),
    };
    let service = WebPushService::load_or_create(&key_path, subject).map_err(|error| {
        tracing::error!(
            target: "gatehouse_server::notifications::web_push",
            %error,
            "failed to initialize VAPID web push service"
        );
        ServerError::Invalid
    })?;
    Ok(Some(Arc::new(service)))
}

pub(super) async fn enqueue_web_push(
    server: &Gatehouse,
    owner: ActorId,
    event: &EventEnvelope,
    was_terminal: bool,
) -> Result<Vec<Change>, ServerError> {
    if server.web_push.is_none() {
        return Ok(Vec::new());
    }
    let Some(event_type) = map_event_kind(&event.event, was_terminal) else {
        return Ok(Vec::new());
    };
    let prefix = format!("{owner}:");
    let page = server
        .store
        .list_prefix(
            "web_push_subscriptions",
            &prefix,
            None,
            MAX_PUSH_SUBSCRIPTIONS_PER_USER as u64,
        )
        .await?;
    let mut changes = Vec::with_capacity(page.documents.len());
    for doc in page.documents {
        let subscription: WebPushSubscriptionRecord =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        let id = format!(
            "{}-{:020}-{}",
            event.session_id, event.sequence, subscription.id
        );
        changes.push(change(
            "web_push_outbox",
            &id,
            None,
            &WebPushDelivery {
                owner,
                subscription_id: subscription.id,
                event_type,
                session_id: event.session_id,
                sequence: event.sequence,
                attempts: 0,
                retry_at: 0,
            },
        )?);
    }
    Ok(changes)
}

fn map_event_kind(event: &HarnessEvent, was_terminal: bool) -> Option<WebPushEventKind> {
    match event {
        HarnessEvent::ApprovalRequested { .. } => Some(WebPushEventKind::ApprovalRequested),
        HarnessEvent::NetworkPromptRequested { .. } => Some(WebPushEventKind::NetworkPrompt),
        HarnessEvent::UserInputRequested { .. } => Some(WebPushEventKind::InputRequested),
        HarnessEvent::TurnCompleted {
            is_success: true, ..
        } => Some(WebPushEventKind::TurnCompleted),
        HarnessEvent::TurnCompleted {
            is_success: false, ..
        } => Some(WebPushEventKind::TurnFailed),
        HarnessEvent::Status {
            status: SessionStatus::Failed,
        } if !was_terminal => Some(WebPushEventKind::SessionFailed),
        _ => None,
    }
}
