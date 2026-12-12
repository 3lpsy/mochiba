use mochiba_errors::ServerError;
use std::{
    future::Future,
    sync::{Arc, Mutex},
};
use tokio_util::{
    sync::CancellationToken,
    task::{TaskTracker, task_tracker::TaskTrackerToken},
};

#[derive(Clone, Default)]
pub struct HttpLifecycle {
    admission: Arc<Mutex<bool>>,
    tasks: TaskTracker,
    drain: CancellationToken,
    cancellation: CancellationToken,
}

impl HttpLifecycle {
    /// Signals active streams and connections to drain cleanly before shutdown.
    pub fn begin_drain(&self) {
        self.drain.cancel();
    }

    pub fn drain_token(&self) -> CancellationToken {
        self.drain.clone()
    }

    pub async fn ensure_stopped(&self) -> Result<(), ServerError> {
        self.cancel();
        tokio::time::timeout(std::time::Duration::from_secs(2), self.wait())
            .await
            .map_err(|_| {
                tracing::error!(target: "gatehouse_server::network::lifecycle",
                    unfinished_scopes = self.pending(),
                    "HTTP disposal deadline reached"
                );
                ServerError::Unavailable
            })
    }

    pub fn track(&self) -> Result<TaskTrackerToken, ServerError> {
        let closed = self
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if *closed {
            return Err(ServerError::Unavailable);
        }
        Ok(self.tasks.token())
    }
    pub fn spawn<F>(&self, future: F) -> Result<(), ServerError>
    where
        F: Future<Output = ()> + Send + 'static,
    {
        let scope = self.track()?;
        let cancellation = self.cancellation.clone();
        let future = gatehouse_telemetry::in_current_context(future);
        tokio::spawn(async move {
            let mut future = Box::pin(future);
            tokio::select! { biased; ()=cancellation.cancelled()=>{}, ()=&mut future=>{} }
            drop(future);
            drop(scope);
        });
        Ok(())
    }
    pub fn complete<F>(scope: TaskTrackerToken, future: F)
    where
        F: Future<Output = ()> + Send + 'static,
    {
        tokio::spawn(async move {
            future.await;
            drop(scope);
        });
    }
    pub(crate) fn cancel(&self) {
        *self
            .admission
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = true;
        self.tasks.close();
        self.drain.cancel();
        self.cancellation.cancel();
    }
    pub(crate) async fn wait(&self) {
        self.tasks.close();
        self.tasks.wait().await;
    }
    pub(crate) fn pending(&self) -> usize {
        self.tasks.len()
    }
}

impl<F> hyper::rt::Executor<F> for HttpLifecycle
where
    F: Future + Send + 'static,
    F::Output: Send,
{
    fn execute(&self, future: F) {
        let _ = self.spawn(async move {
            let _ = future.await;
        });
    }
}
