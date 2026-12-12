use std::{
    fmt,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc::{self, Sender, SyncSender, TrySendError},
    },
    time::{Duration, Instant},
};

use opentelemetry::Context;
use opentelemetry_sdk::{
    Resource,
    error::{OTelSdkError, OTelSdkResult},
    trace::{Span, SpanData, SpanExporter, SpanProcessor},
};

#[derive(Default, Debug)]
pub struct Statistics {
    pub(crate) queued: AtomicU64,
    pub(crate) exported: AtomicU64,
    pub(crate) dropped: AtomicU64,
    pub(crate) failed_batches: AtomicU64,
    pub(crate) failed_batch_spans: AtomicU64,
    pub(crate) pending_spans: AtomicU64,
    pub(crate) shutdown_timeouts: AtomicU64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatisticsSnapshot {
    pub queued: u64,
    pub exported: u64,
    pub dropped: u64,
    pub failed_batches: u64,
    pub failed_batch_spans: u64,
    pub pending_spans: u64,
    pub shutdown_timeouts: u64,
}

impl Statistics {
    pub fn snapshot(&self) -> StatisticsSnapshot {
        StatisticsSnapshot {
            queued: self.queued.load(Ordering::Relaxed),
            exported: self.exported.load(Ordering::Relaxed),
            dropped: self.dropped.load(Ordering::Relaxed),
            failed_batches: self.failed_batches.load(Ordering::Relaxed),
            failed_batch_spans: self.failed_batch_spans.load(Ordering::Relaxed),
            pending_spans: self.pending_spans.load(Ordering::Relaxed),
            shutdown_timeouts: self.shutdown_timeouts.load(Ordering::Relaxed),
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub statistics: Arc<Statistics>,
    pub deadline: Mutex<Option<Instant>>,
    pub deadline_changed: tokio::sync::Notify,
    pub closed: AtomicBool,
    pub worker_finished: AtomicBool,
    /// The collector's host, for the lines that say an export failed. Empty in tests.
    pub endpoint_host: String,
}

pub(crate) enum Control {
    Flush(SyncSender<OTelSdkResult>),
    Shutdown(Instant, SyncSender<OTelSdkResult>),
}

pub(crate) struct Processor {
    spans: SyncSender<SpanData>,
    control: Sender<Control>,
    state: Arc<State>,
    gate: Mutex<()>,
}

impl fmt::Debug for Processor {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.debug_struct("BoundedTraceProcessor")
            .field("statistics", &self.state.statistics.snapshot())
            .finish_non_exhaustive()
    }
}

impl Processor {
    pub(crate) fn new<E: SpanExporter + 'static>(
        mut exporter: E,
        resource: &Resource,
        state: Arc<State>,
    ) -> Result<Self, String> {
        exporter.set_resource(resource);
        let (spans, receiver) = mpsc::sync_channel(256);
        let (control, commands) = mpsc::channel();
        let worker_state = state.clone();
        let executor = crate::executor::Executor::new()?;
        let worker = std::thread::Builder::new()
            .name("gatehouse-otlp".into())
            .spawn(move || {
                let completion = worker_state.clone();
                crate::worker::run(exporter, &receiver, &commands, &worker_state, executor);
                completion.worker_finished.store(true, Ordering::Release);
            })
            .map_err(|_| "telemetry.tracing worker could not start")?;
        // Only the post-disposal acknowledgement may gate shutdown, never a thread join.
        drop(worker);
        Ok(Self {
            spans,
            control,
            state,
            gate: Mutex::new(()),
        })
    }
}

impl SpanProcessor for Processor {
    fn on_start(&self, _span: &mut Span, _context: &Context) {}

    fn on_end(&self, mut span: SpanData) {
        if !span.span_context.is_sampled()
            || span.instrumentation_scope.name() != "gatehouse.explicit"
            || !crate::policy::is_exported_name(span.name.as_ref())
        {
            return;
        }
        // Local events and arbitrary caller attributes never enter the export stream.
        crate::policy::sanitize(&mut span);
        let _gate = self
            .gate
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if self.state.closed.load(Ordering::Acquire) {
            self.state
                .statistics
                .dropped
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        self.state
            .statistics
            .pending_spans
            .fetch_add(1, Ordering::Relaxed);
        match self.spans.try_send(span) {
            Ok(()) => {
                self.state.statistics.queued.fetch_add(1, Ordering::Relaxed);
            }
            Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => {
                self.state
                    .statistics
                    .pending_spans
                    .fetch_sub(1, Ordering::Relaxed);
                let previous = self
                    .state
                    .statistics
                    .dropped
                    .fetch_add(1, Ordering::Relaxed);
                if previous == 0 || (previous + 1).is_power_of_two() {
                    tracing::warn!(
                        dropped_spans = previous + 1,
                        "Telemetry queue dropped spans"
                    );
                }
            }
        }
    }

    fn force_flush(&self) -> OTelSdkResult {
        if self.state.closed.load(Ordering::Acquire) {
            return Err(OTelSdkError::AlreadyShutdown);
        }
        let (sender, receiver) = mpsc::sync_channel(1);
        self.control
            .send(Control::Flush(sender))
            .map_err(|_| OTelSdkError::AlreadyShutdown)?;
        receiver
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| OTelSdkError::Timeout(Duration::from_secs(5)))?
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        {
            let _gate = self
                .gate
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if self.state.closed.swap(true, Ordering::AcqRel) {
                return Ok(());
            }
        }
        let deadline = Instant::now() + timeout;
        *self
            .state
            .deadline
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(deadline);
        self.state.deadline_changed.notify_one();
        let (sender, receiver) = mpsc::sync_channel(1);
        self.control
            .send(Control::Shutdown(deadline, sender))
            .map_err(|_| OTelSdkError::AlreadyShutdown)?;
        let result = receiver
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| OTelSdkError::Timeout(timeout))
            .and_then(|result| result);
        if matches!(result, Err(OTelSdkError::Timeout(_))) {
            self.state
                .statistics
                .shutdown_timeouts
                .fetch_add(1, Ordering::Relaxed);
        }
        result
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        let _ = self.shutdown_with_timeout(Duration::from_secs(5));
    }
}

#[cfg(test)]
#[path = "tests/processor.rs"]
mod tests;
