use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use gatehouse_wire::{EgressTrafficEvent, SessionId};
use tokio::sync::{Notify, mpsc};
use tokio_util::sync::CancellationToken;

use crate::EgressEventSink;

const DEFAULT_RING_CAPACITY: usize = 512;
const MAX_BATCH_SIZE: usize = 64;
const FLUSH_INTERVAL: Duration = Duration::from_millis(250);

/// Batched telemetry payload emitted by `BatchingEventSink` for control-plane transport.
#[derive(Debug, Clone)]
pub struct EgressTrafficBatchPayload {
    pub session_id: SessionId,
    pub events: Vec<EgressTrafficEvent>,
    pub dropped: u64,
}

struct RingState {
    queue: VecDeque<EgressTrafficEvent>,
    dropped: u64,
    capacity: usize,
}

/// Non-blocking bounded drop-oldest event sink that flushes batches every 250ms or 64 events.
pub struct BatchingEventSink {
    state: Arc<Mutex<RingState>>,
    notify: Arc<Notify>,
    cancel: CancellationToken,
}

impl BatchingEventSink {
    pub fn spawn(
        session_id: SessionId,
        outgoing: mpsc::Sender<EgressTrafficBatchPayload>,
    ) -> Arc<Self> {
        Self::spawn_with_capacity(session_id, outgoing, DEFAULT_RING_CAPACITY)
    }

    pub fn spawn_with_capacity(
        session_id: SessionId,
        outgoing: mpsc::Sender<EgressTrafficBatchPayload>,
        capacity: usize,
    ) -> Arc<Self> {
        let cap = capacity.max(1);
        let state = Arc::new(Mutex::new(RingState {
            queue: VecDeque::with_capacity(cap.min(256)),
            dropped: 0,
            capacity: cap,
        }));
        let notify = Arc::new(Notify::new());
        let cancel = CancellationToken::new();

        let task_state = Arc::clone(&state);
        let task_notify = Arc::clone(&notify);
        let task_cancel = cancel.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(FLUSH_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    () = task_cancel.cancelled() => {
                        flush_once(session_id, &task_state, &outgoing);
                        break;
                    }
                    _ = ticker.tick() => {
                        flush_once(session_id, &task_state, &outgoing);
                    }
                    () = task_notify.notified() => {
                        flush_once(session_id, &task_state, &outgoing);
                    }
                }
            }
        });

        Arc::new(Self {
            state,
            notify,
            cancel,
        })
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

impl Drop for BatchingEventSink {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

#[async_trait]
impl EgressEventSink for BatchingEventSink {
    async fn record(&self, event: EgressTrafficEvent) {
        let should_notify = if let Ok(mut guard) = self.state.lock() {
            if guard.queue.len() >= guard.capacity {
                guard.queue.pop_front();
                guard.dropped = guard.dropped.saturating_add(1);
            }
            guard.queue.push_back(event);
            guard.queue.len() >= MAX_BATCH_SIZE
        } else {
            false
        };
        if should_notify {
            self.notify.notify_one();
        }
    }
}

fn flush_once(
    session_id: SessionId,
    state: &Mutex<RingState>,
    outgoing: &mpsc::Sender<EgressTrafficBatchPayload>,
) {
    loop {
        let batch = {
            let Ok(mut guard) = state.lock() else {
                return;
            };
            if guard.queue.is_empty() && guard.dropped == 0 {
                return;
            }
            let take = guard.queue.len().min(MAX_BATCH_SIZE);
            let mut events = Vec::with_capacity(take);
            for _ in 0..take {
                if let Some(ev) = guard.queue.pop_front() {
                    events.push(ev);
                }
            }
            let dropped = std::mem::take(&mut guard.dropped);
            EgressTrafficBatchPayload {
                session_id,
                events,
                dropped,
            }
        };
        let batch_events = batch.events.len() as u64;
        let batch_dropped = batch.dropped;
        if outgoing.try_send(batch).is_err() {
            // Re-credit dropped counts so backpressure losses remain accurately reported.
            if let Ok(mut guard) = state.lock() {
                guard.dropped = guard
                    .dropped
                    .saturating_add(batch_events)
                    .saturating_add(batch_dropped);
            }
            break;
        }
    }
}

/// No-op sink useful for tests or disabled telemetry.
pub struct NullEventSink;

#[async_trait]
impl EgressEventSink for NullEventSink {
    async fn record(&self, _event: EgressTrafficEvent) {}
}
