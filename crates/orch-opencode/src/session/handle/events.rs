use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use gatehouse_wire::{HarnessEvent, SessionStatus};
use orch_driver::DriverError;
use orch_opencode_wire::{OpenCodeEvent, ProviderStatus};

use super::session::OpenCodeSession;
use crate::error;
use crate::http::SseStream;
use crate::session::mapping::map_event;

const MAX_QUEUED_EVENTS: usize = 256;

pub(super) struct EventState {
    pub(super) stream: Option<SseStream>,
    pub(super) pending: VecDeque<HarnessEvent>,
    pub(super) reconnects: u8,
}

impl OpenCodeSession {
    pub(super) async fn receive(&self) -> Result<Option<HarnessEvent>, DriverError> {
        loop {
            if let Some(event) = self.model_events.lock().await.pop_front() {
                return Ok(Some(event));
            }
            if let Some(event) = self.events.lock().await.pending.pop_front() {
                return Ok(Some(event));
            }
            if self.is_closed.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if self.events.lock().await.stream.is_none() {
                self.reconnect().await?;
                continue;
            }
            let closed = self.closed.notified();
            tokio::pin!(closed);
            if self.is_closed.load(Ordering::SeqCst) {
                return Ok(None);
            }
            let next = {
                let mut events = self.events.lock().await;
                match events.stream.as_mut() {
                    Some(stream) => tokio::select! {
                        () = &mut closed => return Ok(None),
                        () = self.model_changed.notified() => continue,
                        next = stream.next_data() => next,
                    },
                    None => continue,
                }
            };
            let Some(data) = next.unwrap_or(None) else {
                self.mark_disconnected().await?;
                continue;
            };
            self.events.lock().await.reconnects = 0;
            let provider_event = OpenCodeEvent::decode(&data).map_err(error::wire)?;
            let mapped = {
                let mut mapping = self.mapping.lock().await;
                map_event(&mut mapping, self.provider_id.as_str(), &provider_event)?
            };
            self.enqueue(mapped).await?;
        }
    }

    async fn mark_disconnected(&self) -> Result<(), DriverError> {
        let mut events = self.events.lock().await;
        events.stream = None;
        events.reconnects = events.reconnects.saturating_add(1);
        if events.reconnects > self.config.max_sse_reconnects {
            return Err(error::protocol(
                "OpenCode event stream exceeded its reconnect limit",
            ));
        }
        push_event(
            &mut events.pending,
            HarnessEvent::Status {
                status: SessionStatus::Disconnected,
            },
        )
    }

    async fn reconnect(&self) -> Result<(), DriverError> {
        let provider = self
            .http
            .get_session(&self.directory, self.provider_id.as_str())
            .await?;
        if provider.id != self.provider_id.as_str() || provider.directory != self.directory {
            return Err(error::protocol(
                "OpenCode reconciliation returned a different session",
            ));
        }
        let statuses = self.http.statuses(&self.directory).await?;
        let status = statuses
            .get(self.provider_id.as_str())
            .ok_or_else(|| error::protocol("OpenCode reconciliation omitted the session"))?;
        let normalized = match status {
            ProviderStatus::Busy | ProviderStatus::Retry { .. } => SessionStatus::Running,
            ProviderStatus::Idle | ProviderStatus::Other(_) => SessionStatus::Ready,
        };
        let stream = self.http.subscribe(&self.directory).await?;
        let mut events = self.events.lock().await;
        events.stream = Some(stream);
        push_event(
            &mut events.pending,
            HarnessEvent::Status { status: normalized },
        )
    }

    async fn enqueue(&self, mapped: Vec<HarnessEvent>) -> Result<(), DriverError> {
        let mut events = self.events.lock().await;
        if events.pending.len().saturating_add(mapped.len()) > MAX_QUEUED_EVENTS {
            return Err(error::protocol("OpenCode normalized event queue is full"));
        }
        events.pending.extend(mapped);
        Ok(())
    }

    pub(in crate::session) async fn close_events(&self) {
        self.closed.notify_one();
        self.events.lock().await.stream = None;
    }
}

fn push_event(queue: &mut VecDeque<HarnessEvent>, event: HarnessEvent) -> Result<(), DriverError> {
    if queue.len() >= MAX_QUEUED_EVENTS {
        return Err(error::protocol("OpenCode normalized event queue is full"));
    }
    queue.push_back(event);
    Ok(())
}
