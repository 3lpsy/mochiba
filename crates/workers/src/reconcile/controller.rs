use super::orphans::reconcile_orphans_pass;
use crate::leases::delete_slot;
use crate::sessions::detach_worker_sessions;
use mochiba_state::{
    Gatehouse, Machine, ServerError,
    service::{change, now},
    workers::Record,
};
use std::{future::Future, path::Path, sync::Arc, time::Duration};
use uuid::Uuid;
use wire_workers::WorkerLeaseState;

const WORKER_RECONCILE_INTERVAL: Duration = Duration::from_secs(5);
const ORPHAN_SWEEP_INTERVAL: Duration = Duration::from_secs(60);

pub trait WorkerReconcile {
    fn configure_worker_templates(
        &mut self,
        path: &Path,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn run_worker_controller(
        &self,
        shutdown: &mut tokio::sync::watch::Receiver<bool>,
    ) -> impl Future<Output = ()> + Send;
    fn reconcile_worker(
        &self,
        id: Uuid,
        slot: &str,
        slot_revision: u64,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn reconcile_orphans(&self) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkerReconcile for Gatehouse {
    async fn configure_worker_templates(&mut self, path: &Path) -> Result<(), ServerError> {
        self.workers = Arc::new(crate::config::load_registry(path).await?);
        Ok(())
    }

    async fn run_worker_controller(&self, shutdown: &mut tokio::sync::watch::Receiver<bool>) {
        if *shutdown.borrow() {
            return;
        }
        // Keep startup orphan cleanup interruptible so slow backends cannot block shutdown.
        tokio::select! {
            _ = shutdown.changed() => return,
            result = self.reconcile_orphans() => {
                if let Err(error) = result {
                    tracing::warn!(target: "gatehouse_server::workers::reconcile", %error, "startup orphan reconciliation delayed");
                }
            }
        }
        let mut tick = tokio::time::interval(WORKER_RECONCILE_INTERVAL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut orphan_tick = tokio::time::interval(ORPHAN_SWEEP_INTERVAL);
        orphan_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Startup sweep already ran above; consume the immediate initial tick.
        orphan_tick.tick().await;
        loop {
            tokio::select! {
                _ = shutdown.changed() => return,
                _ = tick.tick() => {
                    tokio::select! {
                        _ = shutdown.changed() => return,
                        result = reconcile_workers(self) => {
                            if let Err(error) = result {
                                tracing::warn!(target: "gatehouse_server::workers::reconcile", %error, "worker reconciliation delayed");
                            }
                        }
                    }
                }
                _ = orphan_tick.tick() => {
                    tokio::select! {
                        _ = shutdown.changed() => return,
                        result = self.reconcile_orphans() => {
                            if let Err(error) = result {
                                tracing::warn!(target: "gatehouse_server::workers::reconcile", %error, "periodic orphan reconciliation delayed");
                            }
                        }
                    }
                }
            }
        }
    }

    async fn reconcile_worker(
        &self,
        id: Uuid,
        slot: &str,
        slot_revision: u64,
    ) -> Result<(), ServerError> {
        let (doc, mut row): (_, Record) = self.document("worker_leases", &id.to_string()).await?;
        if row.slot != slot {
            return Err(ServerError::Conflict);
        }
        let t = now();
        let machine = self.store.get("machines", &row.lease.machine_id).await?;
        let worker: Option<Machine> = machine
            .as_ref()
            .map(|d| serde_json::from_value(d.value.clone()))
            .transpose()
            .map_err(|_| ServerError::Unavailable)?;
        let online = worker.as_ref().is_some_and(|m| {
            !m.is_revoked && m.last_heartbeat > 0 && m.last_heartbeat.saturating_add(60) > t
        });
        let mut finished = false;
        if row.lease.state == WorkerLeaseState::Ready
            && let Some(session) = row.lease.session_id
            && let Some(document) = self.store.get("sessions", &session.to_string()).await?
        {
            let session: mochiba_state::SessionRecord =
                serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
            finished = session.machine_id == row.lease.machine_id
                && matches!(session.status.as_str(), "completed" | "failed" | "stopped");
        }
        let expired = finished
            || row.lease.expires_at <= t
            || worker.as_ref().is_some_and(|m| m.is_revoked)
            || (matches!(
                row.lease.state,
                WorkerLeaseState::Provisioning | WorkerLeaseState::Enrolling
            ) && row.enroll_deadline <= t
                && !online)
            || (row.lease.state == WorkerLeaseState::Provisioning && row.start_deadline <= t);
        if expired && row.lease.state != WorkerLeaseState::Releasing {
            row.lease.state = WorkerLeaseState::Releasing;
            self.save("worker_leases", &doc.id, Some(doc.revision), &row)
                .await?;
            self.changed.notify_waiters();
            return Ok(());
        }
        if row.lease.state == WorkerLeaseState::Enrolling && online {
            row.lease.state = WorkerLeaseState::Ready;
            self.save("worker_leases", &doc.id, Some(doc.revision), &row)
                .await?;
            self.changed.notify_waiters();
            return Ok(());
        }
        if row.lease.state != WorkerLeaseState::Releasing || row.start_deadline > t {
            return Ok(());
        }
        let mut changes = vec![];
        if let (Some(record), Some(mut m)) = (machine, worker)
            && !m.is_revoked
        {
            m.is_revoked = true;
            m.is_draining = true;
            self.save("machines", &m.id, Some(record.revision), &m)
                .await?;
        }
        detach_worker_sessions(self, &row.lease).await?;
        let template = crate::templates::resolve(self, &row.lease.template_id)
            .await?
            .filter(|v| v.fingerprint == row.backend_fingerprint)
            .ok_or(ServerError::Unavailable)?;
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::DeployerDestroy,
            template.driver.destroy(row.compute_id),
        )
        .await
        .map_err(|_| ServerError::Unavailable)?;
        row.lease.state = WorkerLeaseState::Released;
        changes.push(change("worker_leases", &doc.id, Some(doc.revision), &row)?);
        changes.push(delete_slot(slot.into(), slot_revision));
        self.store.apply(changes).await?;
        self.changed.notify_waiters();
        tracing::info!(target: "gatehouse_server::workers::reconcile", lease=%id,"worker resources released");
        Ok(())
    }

    async fn reconcile_orphans(&self) -> Result<(), ServerError> {
        gatehouse_trace_context::operation_result(
            gatehouse_trace_context::Operation::WorkerOrphans,
            reconcile_orphans_pass(self),
        )
        .await
    }
}

async fn reconcile_workers(server: &Gatehouse) -> Result<(), ServerError> {
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("worker_slots", after.as_deref(), 100)
            .await?;
        for doc in page.documents {
            let id: Uuid =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            let reconciled = gatehouse_trace_context::operation_result(
                gatehouse_trace_context::Operation::WorkerReconcile,
                server.reconcile_worker(id, &doc.id, doc.revision),
            );
            if let Err(error) = reconciled.await {
                tracing::debug!(target: "gatehouse_server::workers::reconcile", lease=%id,%error,"worker reconciliation will retry");
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(());
        }
    }
}
