use std::time::Duration;

use tokio::time::timeout;

use crate::{ProcessSignal, RunningProcess, RuntimeError};

pub async fn ensure_process_terminated(
    process: &dyn RunningProcess,
    grace: Duration,
) -> Result<(), RuntimeError> {
    let _ = process.close_stdin().await;
    let _ = process.signal(ProcessSignal::Terminate).await;
    if let Ok(result) = timeout(grace, process.wait()).await {
        return result.map(|_| ());
    }

    let kill_error = process.signal(ProcessSignal::Kill).await.err();
    match timeout(grace, process.wait()).await {
        Ok(result) => result.map(|_| ()),
        Err(_) => Err(kill_error.unwrap_or(RuntimeError::Timeout("wait for process termination"))),
    }
}
