use std::sync::atomic::Ordering;

use orch_driver::DriverError;
use orch_runtime::ProcessSignal;

use super::OpenCodeSession;

impl OpenCodeSession {
    pub(super) async fn terminate(&self) -> Result<(), DriverError> {
        let mut is_complete = self.termination.lock().await;
        if *is_complete {
            return Ok(());
        }
        self.is_closed.store(true, Ordering::SeqCst);
        self.close_events().await;
        let _ = self
            .http
            .abort(&self.directory, self.provider_id.as_str())
            .await;
        let _ = self.process.signal(ProcessSignal::Terminate).await;
        let process_id = self.process.id().clone();
        let wait = tokio::time::timeout(self.config.termination_grace, self.process.wait()).await;
        let is_reaped_local =
            matches!(wait, Ok(Ok(_))) && self.backend.kind().is_guest_or_local_process();
        if !is_reaped_local {
            self.backend.destroy(&process_id).await?;
        }
        *is_complete = true;
        Ok(())
    }
}
