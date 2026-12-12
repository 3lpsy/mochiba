use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use wire_workers::{WorkerLease, WorkerLeaseState};

#[derive(Default)]
pub struct Registry {
    pub templates: BTreeMap<String, Template>,
    pub endpoint: String,
    pub ca: String,
}
#[derive(Serialize, Deserialize)]
pub struct Record {
    pub lease: WorkerLease,
    pub compute_id: uuid::Uuid,
    pub slot: String,
    pub backend_fingerprint: String,
    pub start_deadline: u64,
    pub enroll_deadline: u64,
}
impl Record {
    pub fn is_live(&self, now: u64) -> bool {
        self.lease.expires_at > now
            && matches!(
                self.lease.state,
                WorkerLeaseState::Provisioning
                    | WorkerLeaseState::Enrolling
                    | WorkerLeaseState::Ready
            )
    }
}

#[derive(Clone)]
pub struct Template {
    pub summary: wire_workers::WorkerTemplate,
    pub driver: Arc<dyn deployer::Backend>,
    pub fingerprint: String,
    pub config: String,
}
