use super::{
    deliver::deliver_notification,
    web_push::deliver_web_push,
    web_push_enqueue::{enqueue_web_push, load_web_push_from_env},
    webhook::enqueue_webhooks,
};
use gatehouse_store::Change;
use gatehouse_wire::{ActorId, EventEnvelope};
use mochiba_state::{Gatehouse, ServerError};
use std::{future::Future, path::Path, sync::Arc, time::Duration};

pub trait NotificationWorker: Sized {
    fn notifications_for(
        &self,
        owner: ActorId,
        event: &EventEnvelope,
        was_terminal: bool,
    ) -> impl Future<Output = Result<Vec<Change>, ServerError>> + Send;
    fn run_notifications(
        &self,
        stop: tokio::sync::watch::Receiver<bool>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn with_notifications_env(self) -> Result<Self, ServerError>;
    fn with_web_push_dir(self, data_dir: &Path) -> Result<Self, ServerError>;
    fn has_notifications(&self) -> bool;
}

impl NotificationWorker for Gatehouse {
    async fn notifications_for(
        &self,
        owner: ActorId,
        event: &EventEnvelope,
        was_terminal: bool,
    ) -> Result<Vec<Change>, ServerError> {
        let mut changes = enqueue_webhooks(self, owner, event).await?;
        changes.extend(enqueue_web_push(self, owner, event, was_terminal).await?);
        Ok(changes)
    }

    async fn run_notifications(
        &self,
        mut stop: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), ServerError> {
        let mut webhook_cursor: Option<String> = None;
        let mut web_push_cursor: Option<String> = None;
        loop {
            if *stop.borrow() {
                return Ok(());
            }
            webhook_cursor = drain_webhook_page(self, webhook_cursor.as_deref(), &stop).await;
            if *stop.borrow() {
                return Ok(());
            }
            if self.web_push.is_some() {
                web_push_cursor =
                    drain_web_push_page(self, web_push_cursor.as_deref(), &stop).await;
            }
            if webhook_cursor.is_none() && web_push_cursor.is_none() {
                tokio::select! {
                    _ = stop.changed() => return Ok(()),
                    () = tokio::time::sleep(Duration::from_secs(2)) => {}
                }
            }
        }
    }

    fn with_notifications_env(mut self) -> Result<Self, ServerError> {
        if let Some(file) = std::env::var_os("MOCHIBA_NOTIFICATIONS") {
            self.notifications = Some(Arc::new(
                notifications::Notifications::load(Path::new(&file))
                    .map_err(|_| ServerError::Invalid)?,
            ));
        }
        Ok(self)
    }

    fn with_web_push_dir(mut self, data_dir: &Path) -> Result<Self, ServerError> {
        self.web_push = load_web_push_from_env(data_dir, self.browser_origin())?;
        Ok(self)
    }

    fn has_notifications(&self) -> bool {
        self.notifications.is_some() || self.web_push.is_some()
    }
}

pub(super) async fn drain_webhook_page(
    server: &Gatehouse,
    cursor: Option<&str>,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> Option<String> {
    match server
        .store
        .list_page("notification_outbox", cursor, 32)
        .await
    {
        Ok(page) => {
            for doc in page.documents {
                if *stop.borrow() {
                    return None;
                }
                let delivered = gatehouse_trace_context::operation_result(
                    gatehouse_trace_context::Operation::NotificationDeliver,
                    deliver_notification(server, doc),
                );
                if let Err(error) = delivered.await {
                    tracing::warn!(
                        target: "gatehouse_server::notifications::worker",
                        %error,
                        "notification delivery deferred"
                    );
                }
            }
            page.next
        }
        Err(error) => {
            tracing::warn!(
                target: "gatehouse_server::notifications::worker",
                %error,
                "notification queue unavailable"
            );
            None
        }
    }
}

pub(super) async fn drain_web_push_page(
    server: &Gatehouse,
    cursor: Option<&str>,
    stop: &tokio::sync::watch::Receiver<bool>,
) -> Option<String> {
    match server.store.list_page("web_push_outbox", cursor, 32).await {
        Ok(page) => {
            for doc in page.documents {
                if *stop.borrow() {
                    return None;
                }
                let delivered = gatehouse_trace_context::operation_result(
                    gatehouse_trace_context::Operation::PushDeliver,
                    deliver_web_push(server, doc),
                );
                if let Err(error) = delivered.await {
                    tracing::warn!(
                        target: "gatehouse_server::notifications::web_push",
                        %error,
                        "web push delivery deferred"
                    );
                }
            }
            page.next
        }
        Err(error) => {
            tracing::warn!(
                target: "gatehouse_server::notifications::web_push",
                %error,
                "web push queue unavailable"
            );
            None
        }
    }
}
