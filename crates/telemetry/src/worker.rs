use std::{
    sync::{
        atomic::Ordering,
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

use opentelemetry_sdk::{
    error::{OTelSdkError, OTelSdkResult},
    trace::{SpanData, SpanExporter},
};

use crate::{
    executor::Executor,
    outage::Outage,
    processor::{Control, State},
};

/// What one batch is given, and so what the client's connect and request get: a setting for
/// the client alone would promise more than this deadline lets it keep.
pub(crate) const EXPORT_TIMEOUT: Duration = Duration::from_secs(2);

async fn bounded_export<E: SpanExporter>(
    exporter: &E,
    spans: Vec<SpanData>,
    state: &State,
    limit: Option<Instant>,
) -> OTelSdkResult {
    let request_deadline = Instant::now() + EXPORT_TIMEOUT;
    let request_deadline = limit.map_or(request_deadline, |limit| limit.min(request_deadline));
    let future = exporter.export(spans);
    tokio::pin!(future);
    loop {
        let deadline = state
            .deadline
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .map_or(request_deadline, |deadline| deadline.min(request_deadline));
        tokio::select! {
            biased;
            () = tokio::time::sleep_until(deadline.into()) => {
                return Err(OTelSdkError::Timeout(EXPORT_TIMEOUT));
            }
            result = &mut future => return result,
            () = state.deadline_changed.notified() => {}
        }
    }
}

fn export<E: SpanExporter>(
    exporter: &E,
    batch: &mut Vec<SpanData>,
    state: &State,
    executor: &Executor,
    limit: Option<Instant>,
    outage: &mut Outage,
) -> OTelSdkResult {
    if batch.is_empty() {
        return Ok(());
    }
    let count = batch.len() as u64;
    let result = executor
        .block_on(bounded_export(
            exporter,
            std::mem::take(batch),
            state,
            limit,
        ))
        .unwrap_or_else(|| {
            Err(OTelSdkError::InternalFailure(
                "exporter runtime is gone".into(),
            ))
        });
    match &result {
        Ok(()) => {
            state
                .statistics
                .exported
                .fetch_add(count, Ordering::Relaxed);
            outage.exported(&state.endpoint_host);
        }
        Err(error) => {
            state
                .statistics
                .failed_batches
                .fetch_add(1, Ordering::Relaxed);
            state
                .statistics
                .failed_batch_spans
                .fetch_add(count, Ordering::Relaxed);
            outage.failed(&state.endpoint_host, error, count);
        }
    }
    state
        .statistics
        .pending_spans
        .fetch_sub(count, Ordering::Relaxed);
    result
}

fn drain<E: SpanExporter>(
    exporter: &E,
    spans: &Receiver<SpanData>,
    batch: &mut Vec<SpanData>,
    state: &State,
    deadline: Instant,
    executor: &Executor,
    outage: &mut Outage,
) -> OTelSdkResult {
    let mut result = Ok(());
    loop {
        while batch.len() < 32 {
            match spans.try_recv() {
                Ok(span) => batch.push(span),
                Err(_) => break,
            }
        }
        if batch.is_empty() {
            return result;
        }
        if Instant::now() >= deadline {
            let count = batch.len() as u64 + spans.try_iter().count() as u64;
            state.statistics.dropped.fetch_add(count, Ordering::Relaxed);
            state
                .statistics
                .pending_spans
                .fetch_sub(count, Ordering::Relaxed);
            batch.clear();
            return Err(OTelSdkError::Timeout(Duration::ZERO));
        }
        let outcome = export(exporter, batch, state, executor, Some(deadline), outage);
        result = result.and(outcome);
    }
}

pub(crate) fn run<E: SpanExporter>(
    exporter: E,
    spans: &Receiver<SpanData>,
    controls: &Receiver<Control>,
    state: &State,
    executor: Executor,
) {
    let mut batch = Vec::with_capacity(32);
    let mut last_export = Instant::now();
    let mut outage = Outage::default();
    loop {
        if let Ok(control) = controls.try_recv() {
            match control {
                Control::Flush(done) => {
                    let result = drain(
                        &exporter,
                        spans,
                        &mut batch,
                        state,
                        Instant::now() + Duration::from_secs(5),
                        &executor,
                        &mut outage,
                    );
                    let _ = done.send(result);
                }
                Control::Shutdown(deadline, done) => {
                    let result = drain(
                        &exporter,
                        spans,
                        &mut batch,
                        state,
                        deadline,
                        &executor,
                        &mut outage,
                    );
                    let shutdown = exporter
                        .shutdown_with_timeout(deadline.saturating_duration_since(Instant::now()));
                    // Completion includes destruction, which may own network runtime resources.
                    drop(exporter);
                    drop(executor);
                    let result = if Instant::now() >= deadline {
                        Err(OTelSdkError::Timeout(Duration::ZERO))
                    } else {
                        result.and(shutdown)
                    };
                    let _ = done.send(result);
                    return;
                }
            }
        }
        match spans.recv_timeout(Duration::from_millis(100)) {
            Ok(span) => batch.push(span),
            Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if batch.len() == 32 || last_export.elapsed() >= Duration::from_secs(1) {
            let _ = export(&exporter, &mut batch, state, &executor, None, &mut outage);
            last_export = Instant::now();
        }
    }
}
