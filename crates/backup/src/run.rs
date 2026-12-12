use std::time::Duration;

use tokio::sync::watch;

use crate::{Backup, files};

/// After a failed copy: soon enough to matter, slow enough not to fill the log.
const RETRY: Duration = Duration::from_secs(300);

impl Backup {
    /// Keep the copy no older than the interval until the server stops.
    pub async fn run(self, mut shutdown: watch::Receiver<bool>) {
        let mut wait = self.due_in();
        loop {
            if *shutdown.borrow() {
                return;
            }
            tokio::select! {
                _ = shutdown.changed() => return,
                () = tokio::time::sleep(wait) => {}
            }
            // A stop does not wait for a copy; the next start removes what it left.
            let written = tokio::select! {
                _ = shutdown.changed() => return,
                written = gatehouse_trace_context::Unit::new(
                    gatehouse_trace_context::Operation::WorkerBackup,
                )
                .with_job("database_copy")
                .run_result(self.write()) => written,
            };
            wait = match written {
                Ok(bytes) => {
                    tracing::info!(bytes, "database copy written");
                    self.interval
                }
                Err(error) => {
                    tracing::error!(%error, "database copy failed");
                    RETRY.min(self.interval)
                }
            };
        }
    }

    /// A restart does not force a copy: the one on disk counts toward the interval.
    pub(crate) fn due_in(&self) -> Duration {
        files::age(&self.path()).map_or(Duration::ZERO, |age| self.interval.saturating_sub(age))
    }
}
