use std::{
    future::pending,
    sync::mpsc,
    time::{Duration, SystemTime},
};

use opentelemetry::{
    InstrumentationScope,
    trace::{SpanContext, SpanId, SpanKind, Status, TraceFlags, TraceId, TraceState},
};

use super::*;

fn span() -> SpanData {
    SpanData {
        span_context: SpanContext::new(
            TraceId::from(1),
            SpanId::from(1),
            TraceFlags::SAMPLED,
            false,
            TraceState::default(),
        ),
        parent_span_id: SpanId::INVALID,
        parent_span_is_remote: false,
        span_kind: SpanKind::Server,
        name: "http.request.handle".into(),
        start_time: SystemTime::UNIX_EPOCH,
        end_time: SystemTime::UNIX_EPOCH + Duration::from_millis(1),
        attributes: Vec::new(),
        dropped_attributes_count: 0,
        events: opentelemetry_sdk::trace::SpanEvents::default(),
        links: opentelemetry_sdk::trace::SpanLinks::default(),
        status: Status::Unset,
        instrumentation_scope: InstrumentationScope::builder("gatehouse.explicit").build(),
    }
}

fn finish_worker(processor: &Processor) {
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if processor.state.worker_finished.load(Ordering::Acquire) {
            break;
        }
        assert!(Instant::now() < deadline, "worker did not complete cleanup");
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[derive(Debug)]
struct DropStall {
    entered: SyncSender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}

impl SpanExporter for DropStall {
    fn export(
        &self,
        _spans: Vec<SpanData>,
    ) -> impl std::future::Future<Output = OTelSdkResult> + Send {
        std::future::ready(Ok(()))
    }
}

impl Drop for DropStall {
    fn drop(&mut self) {
        let _ = self.entered.send(());
        let _ = self.release.get_mut().unwrap().recv();
    }
}

#[test]
fn shutdown_deadline_includes_exporter_destruction_without_an_unbounded_join() {
    let (entered, destruction) = mpsc::sync_channel(1);
    let (release, released) = mpsc::channel();
    let state = Arc::new(State::default());
    let processor = Arc::new(
        Processor::new(
            DropStall {
                entered,
                release: Mutex::new(released),
            },
            &Resource::builder_empty().build(),
            state.clone(),
        )
        .unwrap(),
    );
    let (completed, completion) = mpsc::sync_channel(1);
    let shutting_down = processor.clone();
    let shutdown = std::thread::spawn(move || {
        let started = Instant::now();
        let result = shutting_down.shutdown_with_timeout(Duration::from_millis(250));
        let _ = completed.send((result, started.elapsed()));
    });
    let entered_drop = destruction.recv_timeout(Duration::from_secs(1));
    let outcome = completion.recv_timeout(Duration::from_secs(1));
    // Release before assertions so a failing implementation cannot strand the test worker.
    let _ = release.send(());
    shutdown.join().unwrap();
    finish_worker(&processor);
    entered_drop.unwrap();
    let (result, elapsed) = outcome.expect("shutdown waited beyond its deadline");
    assert!(matches!(result, Err(OTelSdkError::Timeout(_))));
    assert!(elapsed < Duration::from_millis(750));
    assert_eq!(state.statistics.snapshot().shutdown_timeouts, 1);
}

#[derive(Debug)]
struct ExportStall {
    entered: SyncSender<()>,
    cancelled: Arc<AtomicBool>,
}

struct Cancelled(Arc<AtomicBool>);

impl Drop for Cancelled {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl SpanExporter for ExportStall {
    async fn export(&self, _spans: Vec<SpanData>) -> OTelSdkResult {
        let _cancelled = Cancelled(self.cancelled.clone());
        let _ = self.entered.send(());
        pending().await
    }
}

#[test]
fn shutdown_cancels_a_stalled_export_and_counts_undelivered_spans() {
    let (entered, exporting) = mpsc::sync_channel(1);
    let cancelled = Arc::new(AtomicBool::new(false));
    let state = Arc::new(State::default());
    let processor = Processor::new(
        ExportStall {
            entered,
            cancelled: cancelled.clone(),
        },
        &Resource::builder_empty().build(),
        state.clone(),
    )
    .unwrap();
    for _ in 0..32 {
        processor.on_end(span());
    }
    exporting.recv_timeout(Duration::from_secs(1)).unwrap();
    processor.on_end(span());
    let started = Instant::now();
    let result = processor.shutdown_with_timeout(Duration::from_millis(50));
    let elapsed = started.elapsed();
    finish_worker(&processor);
    assert!(matches!(result, Err(OTelSdkError::Timeout(_))));
    assert!(elapsed < Duration::from_millis(750));
    assert!(cancelled.load(Ordering::Acquire));
    let totals = state.statistics.snapshot();
    assert_eq!(totals.queued, 33);
    assert_eq!(totals.exported, 0);
    assert_eq!(totals.failed_batch_spans, 32);
    assert_eq!(totals.dropped, 1);
    assert_eq!(totals.pending_spans, 0);
    assert_eq!(totals.shutdown_timeouts, 1);
    processor.on_end(span());
    assert_eq!(state.statistics.snapshot().pending_spans, 0);
    assert_eq!(state.statistics.snapshot().dropped, 2);
}
