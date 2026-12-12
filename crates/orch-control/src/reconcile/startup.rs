use super::model::ControlLoop;
use crate::ControlError;

impl ControlLoop {
    /// Reconcile any persisted runtimes left by a prior orchestrator process before accepting work.
    pub(super) async fn reconcile_startup(&self) -> Result<(), ControlError> {
        let report = self.manager.ensure_reconciled().await.map_err(|error| {
            tracing::error!(
                reason = error.reason(),
                "startup runtime reconciliation failed"
            );
            ControlError::Dispatch
        })?;
        for session in &report.sessions {
            let mut terminated = 0usize;
            let mut already_exited = 0usize;
            let mut skipped_unverified = 0usize;
            for runtime in &session.runtimes {
                match runtime.outcome {
                    orch_runtime::RuntimeReconcileOutcome::Terminated => terminated += 1,
                    orch_runtime::RuntimeReconcileOutcome::AlreadyExited => already_exited += 1,
                    orch_runtime::RuntimeReconcileOutcome::SkippedUnverified => {
                        skipped_unverified += 1;
                    }
                }
            }
            if skipped_unverified > 0 {
                tracing::warn!(
                    session_id = %session.session_id,
                    backend = ?session.backend,
                    phase = ?session.phase,
                    terminated,
                    already_exited,
                    skipped_unverified,
                    "reconciled persisted session with unverified runtime identity"
                );
            } else {
                tracing::info!(
                    session_id = %session.session_id,
                    backend = ?session.backend,
                    phase = ?session.phase,
                    terminated,
                    already_exited,
                    "reconciled persisted session on startup"
                );
            }
        }
        Ok(())
    }
}
