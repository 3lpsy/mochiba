use super::model::{Record, Run};
use crate::access::workflow_launch_access;
use gatehouse_conversation::{ForkCheckpoint, RestoreScope};
use mochiba_conversations::ConversationCheckpointsFork as _;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workers::WorkerLeases as _;
use wire_workers::{LeaseRequest, WorkerLeaseState};
use wire_workflows::WorkflowTarget;

pub(super) async fn prepare_workflow_session(
    server: &Gatehouse,
    actor: &Principal,
    record: &Record,
    run: &Run,
) -> Result<bool, ServerError> {
    let source = workflow_launch_access(server, actor, record).await?;
    let destination = run.view.session;
    let (machine_id, path) = match &record.definition.target {
        WorkflowTarget::Thread => return Ok(true),
        WorkflowTarget::FreshSession => (source.machine_id.clone(), None),
        WorkflowTarget::WorkerTemplate { template_id } => {
            let lease = server
                .request_worker(
                    actor,
                    destination.as_uuid(),
                    &LeaseRequest {
                        template_id: template_id.clone(),
                        session_id: Some(destination),
                    },
                )
                .await?;
            match lease.state {
                WorkerLeaseState::Ready => {}
                WorkerLeaseState::Provisioning | WorkerLeaseState::Enrolling => {
                    return Ok(false);
                }
                WorkerLeaseState::Releasing | WorkerLeaseState::Released => {
                    return Err(ServerError::RuntimeUnavailable);
                }
            }
            // This worker belongs exclusively to this new session and starts in its configured root.
            let (_, profile): (_, mochiba_state::Profile) = server
                .document("profiles", &lease.profile_id.to_string())
                .await?;
            let root = if profile.execution.is_worker_identity() {
                None
            } else {
                Some(
                    profile
                        .workspace_roots
                        .first()
                        .ok_or(ServerError::Invalid)?
                        .clone(),
                )
            };
            (lease.machine_id, root)
        }
    };
    server
        .launch_child_session(
            actor,
            &source,
            &ForkCheckpoint {
                destination,
                launch_id: run.launch,
                is_review: false,
                machine_id,
                scope: RestoreScope::Conversation,
                target: None,
                workspace_path: path,
                workspace_id: None,
            },
            Some(&record.definition.name),
        )
        .await?;
    let session = server.session(actor, &destination.to_string()).await?.value;
    match session.status.as_str() {
        "ready" => Ok(true),
        "failed" | "stopped" | "reconciliation_required" => Err(ServerError::RuntimeUnavailable),
        _ => Ok(false),
    }
}
