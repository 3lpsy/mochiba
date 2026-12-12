use std::future::Future;

use tokio::runtime::{Builder, Runtime};

pub(crate) struct Executor(Option<Runtime>);

impl Executor {
    pub(crate) fn new() -> Result<Self, String> {
        // Pooled connections must notice collector disconnects while the batch worker waits.
        Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("gatehouse-otlp-io")
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .map(|runtime| Self(Some(runtime)))
            .map_err(|_| "telemetry.tracing runtime could not start".into())
    }

    /// `None` only after the runtime was given up, which `Drop` alone does.
    pub(crate) fn block_on<F: Future>(&self, future: F) -> Option<F::Output> {
        self.0.as_ref().map(|runtime| runtime.block_on(future))
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            // libc DNS cannot be cancelled; at most one resolver thread may finish later.
            runtime.shutdown_background();
        }
    }
}

#[cfg(test)]
#[path = "tests/executor.rs"]
mod tests;
