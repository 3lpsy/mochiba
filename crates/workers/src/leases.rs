use deployer::Bootstrap;
use gatehouse_store::Change;
use mochiba_enrollment::EnrollmentService as _;
use mochiba_state::{
    Gatehouse, Principal, Profile, ServerError,
    service::{change, digest, now},
    workers::{Record, Template},
};
use std::{future::Future, time::Duration};
use uuid::Uuid;
use wire_workers::{WorkerLease, WorkerLeaseState};

pub trait WorkerLeases {
    fn worker_template(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Template, ServerError>> + Send;
    fn request_worker(
        &self,
        actor: &Principal,
        id: Uuid,
        req: &wire_workers::LeaseRequest,
    ) -> impl Future<Output = Result<WorkerLease, ServerError>> + Send;
    fn release_worker(
        &self,
        actor: &Principal,
        id: Uuid,
    ) -> impl Future<Output = Result<WorkerLease, ServerError>> + Send;
    fn ensure_workflow_template(
        &self,
        actor: &Principal,
        id: &str,
        profile: gatehouse_wire::ProfileId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl WorkerLeases for Gatehouse {
    async fn worker_template(&self, actor: &Principal, id: &str) -> Result<Template, ServerError> {
        let template = crate::templates::resolve(self, id)
            .await?
            .ok_or(ServerError::NotFound)?;
        let (_, profile): (_, Profile) = self
            .document("profiles", &template.summary.profile_id.to_string())
            .await?;
        if !profile.enabled
            || !actor.is_profile_allowed(profile.id)
            || !actor.is_target_allowed(&profile.execution)
        {
            return Err(ServerError::Forbidden);
        }
        Ok(template)
    }
    async fn request_worker(
        &self,
        actor: &Principal,
        id: Uuid,
        req: &wire_workers::LeaseRequest,
    ) -> Result<WorkerLease, ServerError> {
        let template_id = &req.template_id;
        if req
            .session_id
            .is_some_and(|session| session.as_uuid() != id)
            || id.get_version_num() != 7
        {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let template = self.worker_template(actor, template_id).await?;
        if let Some(previous) = self.store.get("worker_leases", &id.to_string()).await? {
            let record: Record =
                serde_json::from_value(previous.value).map_err(|_| ServerError::Unavailable)?;
            if record.lease.owner != actor.actor_id {
                return Err(ServerError::NotFound);
            }
            if record.lease.template_id != *template_id || record.lease.session_id != req.session_id
            {
                return Err(ServerError::Conflict);
            }
            return Ok(record.lease);
        }
        let compute_id = Uuid::now_v7();
        let (token, enrollment) = self
            .prepare_machine_enrollment(
                mochiba_enrollment::MintEnrollment {
                    machine_name: Bootstrap::machine_name(compute_id),
                    profile_id: template.summary.profile_id,
                    requires_approval: false,
                },
                Some(id.to_string()),
            )
            .await?;
        let enrollment_change =
            change("enrollments", &digest(token.as_bytes()), None, &enrollment)?;
        let t = now();
        let lease = WorkerLease {
            id,
            session_id: req.session_id,
            owner: actor.actor_id,
            profile_id: template.summary.profile_id,
            template_id: template_id.to_owned(),
            machine_id: enrollment.machine_id,
            expires_at: t + template.summary.lifetime_seconds,
            state: WorkerLeaseState::Provisioning,
        };
        let mut record = Record {
            compute_id,
            lease: lease.clone(),
            slot: String::new(),
            backend_fingerprint: template.fingerprint.clone(),
            start_deadline: t + 1440,
            enroll_deadline: enrollment.expires_at,
        };
        reserve_worker_slot(self, &template, &mut record, &enrollment_change).await?;
        let server = self.clone();
        let backend = template.driver.clone();
        let bootstrap = Bootstrap {
            endpoint: self.workers.endpoint.clone(),
            server_ca: self.workers.ca.clone(),
            token,
            orchestrator_config: template.config.clone(),
        };
        tracing::info!(target: "gatehouse_server::workers::leases", lease=%id, owner=%actor.actor_id,template=%template_id,"worker requested");
        // Provisioning outlives the request but stays in its trace.
        tokio::spawn(gatehouse_trace_context::in_current_context(async move {
            let provisioned = tokio::time::timeout(
                Duration::from_mins(22),
                gatehouse_trace_context::operation_result(
                    gatehouse_trace_context::Operation::DeployerCreate,
                    backend.provision(compute_id, &bootstrap),
                ),
            )
            .await
            .is_ok_and(|r| r.is_ok());
            if let Err(err) = finish_worker_provision(&server, id, provisioned).await {
                tracing::warn!(target: "gatehouse_server::workers::leases", lease=%id,%err,"worker provision result awaits reconciliation");
            }
        }));
        Ok(lease)
    }
    async fn release_worker(
        &self,
        actor: &Principal,
        id: Uuid,
    ) -> Result<WorkerLease, ServerError> {
        let _guard = self.mutation.lock().await;
        let (doc, mut row): (_, Record) = self.document("worker_leases", &id.to_string()).await?;
        if actor.actor_id != row.lease.owner && !actor.is_admin {
            return Err(ServerError::NotFound);
        }
        if !matches!(
            row.lease.state,
            WorkerLeaseState::Releasing | WorkerLeaseState::Released
        ) {
            row.lease.state = WorkerLeaseState::Releasing;
            self.save("worker_leases", &doc.id, Some(doc.revision), &row)
                .await?;
            self.changed.notify_waiters();
            tracing::info!(target: "gatehouse_server::workers::leases", lease=%id,actor=%actor.actor_id,"worker release requested");
        }
        Ok(row.lease)
    }
    async fn ensure_workflow_template(
        &self,
        actor: &Principal,
        id: &str,
        profile: gatehouse_wire::ProfileId,
    ) -> Result<(), ServerError> {
        if self.worker_template(actor, id).await?.summary.profile_id != profile {
            return Err(ServerError::Forbidden);
        }
        Ok(())
    }
}
async fn reserve_worker_slot(
    server_state: &Gatehouse,
    template: &Template,
    record: &mut Record,
    enrollment_change: &Change,
) -> Result<(), ServerError> {
    for n in 0..template.summary.capacity {
        let slot = format!("{}-{n}", template.summary.id);
        if server_state
            .store
            .get("worker_slots", &slot)
            .await?
            .is_some()
        {
            continue;
        }
        record.slot.clone_from(&slot);
        match server_state
            .store
            .apply(vec![
                enrollment_change.clone(),
                change("worker_slots", &slot, None, &record.lease.id)?,
                change("worker_leases", &record.lease.id.to_string(), None, record)?,
            ])
            .await
        {
            Ok(_) => return Ok(()),
            Err(gatehouse_store::StoreError::Conflict) => (),
            Err(err) => return Err(err.into()),
        }
    }
    Err(ServerError::Conflict)
}

async fn finish_worker_provision(
    server_state: &Gatehouse,
    id: Uuid,
    success: bool,
) -> Result<(), ServerError> {
    let _guard = server_state.mutation.lock().await;
    let (doc, mut row): (_, Record) = server_state
        .document("worker_leases", &id.to_string())
        .await?;
    // An interrupted transport may finish creating the remote resource after the caller returns.
    row.start_deadline = if success { 0 } else { now() + 120 };
    if row.lease.state == WorkerLeaseState::Provisioning {
        row.lease.state = if success && row.is_live(now()) {
            WorkerLeaseState::Enrolling
        } else {
            WorkerLeaseState::Releasing
        };
    }
    server_state
        .save("worker_leases", &doc.id, Some(doc.revision), &row)
        .await?;
    server_state.changed.notify_waiters();
    Ok(())
}
pub(super) fn delete_slot(id: String, revision: u64) -> Change {
    Change {
        kind: "worker_slots".into(),
        id,
        expected_revision: Some(revision),
        value: None,
    }
}
