use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use opentelemetry::trace::{Status, TraceContextExt};
use opentelemetry::{Context, KeyValue};

use crate::operation::Operation;
use crate::outbound::Noted;
use crate::statements::{Statements, set_statements};

const FAILED: &str = "operation.failed";
const CANCELLED: &str = "operation.cancelled";

const DEFAULT_SLOW_OUTBOUND_MS: u64 = 30_000;

/// One threshold for every outbound call; 0 turns the warning off.
static SLOW_OUTBOUND_MS: AtomicU64 = AtomicU64::new(DEFAULT_SLOW_OUTBOUND_MS);

/// Sets what counts as a slow outbound call (`<PREFIX>_LOG_SLOW_OUTBOUND_MS`). Zero means never warn.
pub fn set_slow_outbound_threshold(threshold: Duration) {
    let millis = u64::try_from(threshold.as_millis()).unwrap_or(u64::MAX);
    SLOW_OUTBOUND_MS.store(millis, Ordering::Relaxed);
}

pub fn slow_outbound_threshold() -> Duration {
    Duration::from_millis(SLOW_OUTBOUND_MS.load(Ordering::Relaxed))
}

/// How a unit ended, for its line.
enum Ending<'a> {
    Finished,
    Failed(&'a str),
    Cancelled,
}

/// Ends a unit exactly once: its span, and the one line that says how it went. A unit that
/// is dropped before it ends is cancelled, which is how a request's deadline shows.
pub(crate) struct Completion {
    pub(crate) context: Context,
    pub(crate) local: tracing::Span,
    operation: Operation,
    started: Instant,
    /// The notes of an outbound unit; none for work inside the process.
    noted: Option<Arc<Noted>>,
    is_ended: bool,
}

impl Completion {
    pub(crate) fn new(
        operation: Operation,
        context: Context,
        local: tracing::Span,
        noted: Option<Arc<Noted>>,
    ) -> Self {
        Self {
            context,
            local,
            operation,
            started: Instant::now(),
            noted,
            is_ended: false,
        }
    }

    fn end(&mut self, category: Option<&'static str>) {
        let span = self.context.span();
        if let Some(category) = category {
            span.set_attribute(KeyValue::new("error.type", category));
            span.set_status(Status::error(category));
        }
        self.is_ended = true;
        span.end();
    }

    /// `error` is the unit's failure as text, causes included when its type keeps them.
    pub(crate) fn finish(mut self, error: Option<&str>, db: Statements) {
        set_statements(&self.context, db);
        self.end(error.is_some().then_some(FAILED));
        let ending = error.map_or(Ending::Finished, Ending::Failed);
        self.local.in_scope(|| self.log(&ending, db));
    }

    fn elapsed_ms(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn log(&self, ending: &Ending<'_>, db: Statements) {
        match &self.noted {
            Some(noted) => self.log_outbound(noted, ending),
            None => self.log_inner(ending, db),
        }
    }

    /// Work inside the process: one line at debug, since its owner reports a failure.
    fn log_inner(&self, ending: &Ending<'_>, db: Statements) {
        let elapsed_ms = self.elapsed_ms();
        let (db_statements, db_ms) = (db.count, db.elapsed_ms());
        match ending {
            Ending::Cancelled => tracing::debug!(elapsed_ms, "operation cancelled"),
            Ending::Finished | Ending::Failed(_) => {
                let failed = matches!(ending, Ending::Failed(_));
                tracing::debug!(
                    elapsed_ms,
                    failed,
                    db_statements,
                    db_ms,
                    "operation finished"
                );
            }
        }
    }

    /// A call that left the process: the same line for every destination. It is a warning
    /// when the call failed, was answered outside 2xx, was dropped or was slow.
    fn log_outbound(&self, noted: &Noted, ending: &Ending<'_>) {
        let elapsed_ms = self.elapsed_ms();
        let destination = self.operation.destination();
        let (peer_host, peer_path) = noted.peer();
        let (peer_host, peer_path) = (peer_host.as_deref(), peer_path.as_deref());
        let status = noted.status();
        let attempts = noted.attempts();
        let upstream_code = noted.code();
        let upstream_code = upstream_code.as_deref();
        let is_refused = status.is_some_and(|code| !self.operation.is_answer(code));
        let slow_outbound_ms = SLOW_OUTBOUND_MS.load(Ordering::Relaxed);
        let is_slow = slow_outbound_ms > 0 && elapsed_ms >= slow_outbound_ms;
        match ending {
            Ending::Cancelled => tracing::warn!(
                destination,
                peer_host,
                peer_path,
                status,
                attempts,
                elapsed_ms,
                "outbound call cancelled"
            ),
            Ending::Failed(error) => tracing::warn!(
                destination,
                peer_host,
                peer_path,
                status,
                attempts,
                upstream_code,
                elapsed_ms,
                error,
                "outbound call failed"
            ),
            Ending::Finished if is_refused => tracing::warn!(
                destination,
                peer_host,
                peer_path,
                status,
                attempts,
                upstream_code,
                elapsed_ms,
                "outbound call failed"
            ),
            Ending::Finished if is_slow => tracing::warn!(
                destination,
                peer_host,
                peer_path,
                status,
                attempts,
                elapsed_ms,
                slow_outbound_ms,
                "slow outbound call"
            ),
            Ending::Finished => tracing::debug!(
                destination,
                peer_host,
                peer_path,
                status,
                attempts,
                elapsed_ms,
                "outbound call finished"
            ),
        }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        if !self.is_ended {
            self.end(Some(CANCELLED));
            let local = self.local.clone();
            local.in_scope(|| self.log(&Ending::Cancelled, Statements::default()));
        }
    }
}
