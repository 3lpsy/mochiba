use super::records::{ChildJob, StoredRun};
use crate::records::child_status_change;
use futures_util::{StreamExt, stream};
use gatehouse_conversation::ChildStatus;
use gatehouse_store::Change;
use gatehouse_wire::{CommandDelivery, CommandEnvelope, HarnessCommand, SessionAction, SessionId};
use mochiba_accounts::User;
use mochiba_conversations::{
    ConversationCheckpointsFork as _, ConversationCheckpointsRecords as _,
};
use mochiba_session_commands::SessionCommands as _;
use mochiba_sessions::SessionCommandDelivery as _;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, service::now};
use mochiba_workers::WorkerLeases as _;
use std::future::Future;
use wire_workers::{LeaseRequest, WorkerLeaseState};

pub trait DelegationJobs {
    fn run_delegation_jobs(
        &self,
        shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
    fn advance_delegated_child(
        &self,
        child: SessionId,
    ) -> impl Future<Output = Result<(), ServerError>> + Send;
}

impl DelegationJobs for Gatehouse {
    async fn run_delegation_jobs(
        &self,
        mut shutdown: tokio::sync::watch::Receiver<bool>,
    ) -> Result<(), ServerError> {
        let mut clock = tokio::time::interval(std::time::Duration::from_secs(3));
        loop {
            tokio::select! {_=shutdown.changed()=>return Ok(()),_=clock.tick()=>{}}
            let mut cursor = None;
            loop {
                let page = match self
                    .store
                    .list_page("delegation_jobs", cursor.as_deref(), 32)
                    .await
                {
                    Ok(page) => page,
                    Err(error) => {
                        tracing::warn!(target: "gatehouse_server::delegations::jobs", %error,"could not read delegated tasks");
                        break;
                    }
                };
                let work = stream::iter(page.documents).for_each_concurrent(4, |doc| async move {
                    if let Ok(child) = doc.id.parse::<SessionId>()
                        && let Err(error) = gatehouse_trace_context::Unit::new(
                            gatehouse_trace_context::Operation::DelegationAdvance,
                        )
                        .with_session(&child.to_string())
                        .run_result(self.advance_delegated_child(child))
                        .await
                        && !matches!(error, ServerError::Conflict | ServerError::NotFound)
                    {
                        tracing::warn!(target: "gatehouse_server::delegations::jobs", %child,%error,"delegated run deferred");
                    }
                });
                tokio::select! {_=shutdown.changed()=>return Ok(()),()=work=>{}}
                cursor = page.next;
                if cursor.is_none() {
                    break;
                }
            }
        }
    }
    async fn advance_delegated_child(&self, child: SessionId) -> Result<(), ServerError> {
        let (doc, job): (_, ChildJob) =
            self.document("delegation_jobs", &child.to_string()).await?;
        let final_state = match dispatch_child(self, &job).await {
            Ok(Some(CommandDelivery::Pending)) => {
                return Ok(());
            }
            Ok(Some(CommandDelivery::Accepted)) => (ChildStatus::Running, None),
            Ok(Some(CommandDelivery::Rejected { message })) => (ChildStatus::Failed, Some(message)),
            Ok(None) => return Ok(()),
            Err(ServerError::Forbidden | ServerError::Unauthenticated) => (
                ChildStatus::Failed,
                Some("Current grants do not permit this task.".to_owned()),
            ),
            Err(ServerError::Invalid | ServerError::NotFound) => (
                ChildStatus::Failed,
                Some("The selected target or checkpoint is unavailable.".to_owned()),
            ),
            Err(error) if now() >= job.expires_at => (
                ChildStatus::Failed,
                Some(format!("Task admission expired: {error}")),
            ),
            Err(error) => return Err(error),
        };
        if final_state.0 == ChildStatus::Failed && job.worker_template_id.is_some() {
            let _ = self.release_worker(&job.actor, child.as_uuid()).await;
        }
        let _guard = self.mutation.lock().await;
        let mut changes = vec![Change {
            kind: "delegation_jobs".into(),
            id: child.to_string(),
            expected_revision: Some(doc.revision),
            value: None,
        }];
        let owner_id = format!("{}-{child}", job.actor.actor_id);
        if let Some(owner) = self.store.get("delegation_job_owners", &owner_id).await? {
            changes.push(Change {
                kind: "delegation_job_owners".into(),
                id: owner_id,
                expected_revision: Some(owner.revision),
                value: None,
            });
        }
        changes.extend(
            child_status_change(
                self,
                job.source,
                job.run,
                child,
                final_state.0,
                final_state.1,
            )
            .await?,
        );
        self.store.apply(changes).await?;
        Ok(())
    }
}
async fn dispatch_child(
    server: &Gatehouse,
    job: &ChildJob,
) -> Result<Option<CommandDelivery>, ServerError> {
    let actor = delegation_grant(server, job).await?;
    let child = job.fork.destination;
    if server
        .store
        .get("commands", &job.command.to_string())
        .await?
        .is_some()
    {
        return Ok(Some(
            server.command_delivery(&actor, child, job.command).await?,
        ));
    }
    if now() >= job.expires_at {
        return Err(ServerError::Conflict);
    }
    let (_, run): (_, StoredRun) = server
        .document("delegated_runs", &format!("{}-{}", job.source, job.run))
        .await?;
    let mut fork = job.fork.clone();
    if let Some(template_id) = &job.worker_template_id {
        let lease = server
            .request_worker(
                &actor,
                child.as_uuid(),
                &LeaseRequest {
                    template_id: template_id.clone(),
                    session_id: Some(child),
                },
            )
            .await?;
        match lease.state {
            WorkerLeaseState::Ready => {}
            WorkerLeaseState::Provisioning | WorkerLeaseState::Enrolling => return Ok(None),
            WorkerLeaseState::Releasing | WorkerLeaseState::Released => {
                return Err(ServerError::NotFound);
            }
        }
        fork.machine_id = lease.machine_id;
        let (_, profile): (_, Profile) = server
            .document("profiles", &lease.profile_id.to_string())
            .await?;
        apply_jit_default_workspace(&mut fork, &profile)?;
    }
    server
        .fork_checkpoint(&actor, job.source, job.sequence, &fork)
        .await?;
    let actor = delegation_grant(server, job).await?;
    if now() >= job.expires_at {
        return Err(ServerError::Conflict);
    }
    server
        .command(
            &actor,
            CommandEnvelope {
                session_id: child,
                actor_id: actor.actor_id,
                command_id: job.command,
                command: HarnessCommand::SendMessage {
                    turn_id: job.turn,
                    text: run.view.prompt,
                },
            },
        )
        .await?;
    Ok(Some(
        server.command_delivery(&actor, child, job.command).await?,
    ))
}

async fn delegation_grant(server: &Gatehouse, job: &ChildJob) -> Result<Principal, ServerError> {
    let (_, user): (_, User) = server
        .document("users", &job.actor.actor_id.to_string())
        .await?;
    if !user.enabled || user.auth_epoch != job.epoch {
        return Err(ServerError::Forbidden);
    }
    let mut actor = job.actor.clone();
    if !user.principal.is_admin {
        if actor.is_admin {
            actor = user.principal;
        } else {
            actor
                .profiles
                .retain(|id| user.principal.profiles.contains(id));
            actor
                .targets
                .retain(|id| user.principal.targets.contains(id));
        }
    }
    server
        .checkpoint_access(&actor, job.source, SessionAction::Start)
        .await?;
    server
        .checkpoint_access(&actor, job.source, SessionAction::SendInput)
        .await?;
    Ok(actor)
}

pub(crate) fn apply_jit_default_workspace(
    fork: &mut gatehouse_conversation::ForkCheckpoint,
    profile: &Profile,
) -> Result<(), ServerError> {
    if fork.workspace_path.is_some()
        || fork.workspace_id.is_some()
        || fork.scope == gatehouse_conversation::RestoreScope::ConversationAndFiles
        || profile.execution.is_worker_identity()
    {
        return Ok(());
    }
    fork.workspace_path = Some(
        profile
            .workspace_roots
            .first()
            .ok_or(ServerError::Invalid)?
            .clone(),
    );
    Ok(())
}
