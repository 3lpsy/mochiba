use std::future::Future;

use gatehouse_wire::{AgentSpawnedChildView, HarnessKind, ProfileId, SessionId};
use mochiba_agent_tools_store::{AgentToolLineage as _, PENDING_SPAWNS_KIND};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord, workers::Record};
use mochiba_workers::WorkerTemplates as _;
use serde::Deserialize;

#[derive(Deserialize)]
struct PendingJitSummary {
    harness: HarnessKind,
    profile_id: ProfileId,
    status: String,
}

pub trait AgentToolManagement {
    fn session_agent_tool_children(
        &self,
        actor: &Principal,
        session_id: SessionId,
    ) -> impl Future<Output = Result<Vec<AgentSpawnedChildView>, ServerError>> + Send;
}

impl AgentToolManagement for Gatehouse {
    async fn session_agent_tool_children(
        &self,
        actor: &Principal,
        session_id: SessionId,
    ) -> Result<Vec<AgentSpawnedChildView>, ServerError> {
        let (_, session): (_, SessionRecord) =
            self.document("sessions", &session_id.to_string()).await?;
        if !actor.is_admin && session.owner_id != actor.actor_id {
            return Err(ServerError::Forbidden);
        }
        let lineage = self.session_lineage(session_id).await?;
        let mut children = Vec::with_capacity(lineage.child_session_ids.len());
        for child_id in lineage.child_session_ids {
            let child_lineage = self.session_lineage(child_id).await?;
            let (backend, lease_state, lease_machine) =
                if let Some(lease_id) = child_lineage.worker_lease_id {
                    let lease_rec = self
                        .store
                        .get("worker_leases", &lease_id.to_string())
                        .await?
                        .and_then(|row| serde_json::from_value::<Record>(row.value).ok());
                    let lease_state = lease_rec
                        .as_ref()
                        .map(|rec| format!("{:?}", rec.lease.state).to_lowercase());
                    let lease_machine = lease_rec
                        .map(|rec| rec.lease.machine_id)
                        .unwrap_or_default();
                    let backend = match child_lineage.template_id.as_deref() {
                        Some(tid) => self
                            .find_worker_template(tid)
                            .await?
                            .map(|tpl| tpl.summary.backend.as_str().to_owned()),
                        None => None,
                    };
                    (backend, lease_state, lease_machine)
                } else {
                    (None, None, String::new())
                };
            if let Some(doc) = self.store.get("sessions", &child_id.to_string()).await? {
                let record: SessionRecord =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                children.push(AgentSpawnedChildView {
                    session_id: child_id,
                    harness: record.start.request.harness,
                    profile_id: record.start.request.profile_id,
                    machine_id: record.machine_id,
                    status: record.status,
                    spawn_depth: child_lineage.spawn_depth,
                    worker_lease_id: child_lineage.worker_lease_id,
                    template_id: child_lineage.template_id,
                    backend,
                    lease_state,
                });
            } else if let Some(pending_doc) = self
                .store
                .get(PENDING_SPAWNS_KIND, &child_id.to_string())
                .await?
                && let Ok(pending) = serde_json::from_value::<PendingJitSummary>(pending_doc.value)
                && pending.status == "provisioning"
            {
                children.push(AgentSpawnedChildView {
                    session_id: child_id,
                    harness: pending.harness,
                    profile_id: pending.profile_id,
                    machine_id: lease_machine,
                    status: pending.status,
                    spawn_depth: child_lineage.spawn_depth,
                    worker_lease_id: child_lineage.worker_lease_id,
                    template_id: child_lineage.template_id,
                    backend,
                    lease_state,
                });
            }
        }
        Ok(children)
    }
}
