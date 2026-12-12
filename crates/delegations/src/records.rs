use super::admission::{build_children, validate_request};
use gatehouse_conversation::{
    ChildStatus, DelegateTask, DelegatedRun, DelegationPage, ForkCheckpoint,
};
use gatehouse_store::Change;
use gatehouse_wire::{CommandId, RequestId, SessionAction, SessionId, TurnId};
use mochiba_accounts::User;
use mochiba_conversations::{
    ConversationCheckpointsLegacy as _, ConversationCheckpointsRecords as _,
};
use mochiba_state::{Gatehouse, Principal, ServerError, service::change};
use mochiba_workers::WorkerLeases as _;
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct ChildJob {
    pub source: SessionId,
    pub sequence: u64,
    pub run: RequestId,
    pub fork: ForkCheckpoint,
    #[serde(default)]
    pub worker_template_id: Option<String>,
    pub actor: Principal,
    pub epoch: u64,
    pub expires_at: u64,
    pub command: CommandId,
    pub turn: TurnId,
}
#[derive(Serialize, Deserialize)]
pub(super) struct StoredRun {
    pub request: DelegateTask,
    pub owner: gatehouse_wire::ActorId,
    pub view: DelegatedRun,
}

pub trait DelegationRecords {
    fn delegate_task(
        &self,
        actor: &Principal,
        source: SessionId,
        request: DelegateTask,
    ) -> impl Future<Output = Result<DelegatedRun, ServerError>> + Send;
    fn delegated_runs(
        &self,
        actor: &Principal,
        source: SessionId,
        after: Option<RequestId>,
    ) -> impl Future<Output = Result<DelegationPage, ServerError>> + Send;
    fn child_outcome(
        &self,
        event: &gatehouse_wire::EventEnvelope,
    ) -> impl Future<Output = Result<Option<Change>, ServerError>> + Send;
}

impl DelegationRecords for Gatehouse {
    async fn delegate_task(
        &self,
        actor: &Principal,
        source: SessionId,
        request: DelegateTask,
    ) -> Result<DelegatedRun, ServerError> {
        validate_request(&request)?;
        self.checkpoint_access(actor, source, SessionAction::Observe)
            .await?;
        self.checkpoint_access(actor, source, SessionAction::SendInput)
            .await?;
        let source_record = self
            .checkpoint_access(actor, source, SessionAction::Start)
            .await?;
        for target in &request.targets {
            if let Some(template_id) = &target.worker_template_id {
                self.ensure_workflow_template(
                    actor,
                    template_id,
                    source_record.start.request.profile_id,
                )
                .await?;
            }
        }
        let checkpoint = self.checkpoint_at(actor, source, request.sequence).await?;
        if request.scope == gatehouse_conversation::RestoreScope::ConversationAndFiles
            && !checkpoint.has_workspace_changeset
        {
            return Err(ServerError::Invalid);
        }
        let _guard = self.mutation.lock().await;
        let key = format!("{source}-{}", request.id);
        if let Some(doc) = self.store.get("delegated_runs", &key).await? {
            let prior: StoredRun =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            return if prior.owner == actor.actor_id && prior.request == request {
                Ok(prior.view)
            } else {
                Err(ServerError::Conflict)
            };
        }
        let (_, user): (_, User) = self.document("users", &actor.actor_id.to_string()).await?;
        if !user.enabled {
            return Err(ServerError::Forbidden);
        }
        let prefix = format!("{}-", actor.actor_id);
        let queued = self
            .store
            .list_prefix("delegation_job_owners", &prefix, None, 64)
            .await?;
        if queued.documents.len() + request.targets.len() > 64 {
            return Err(ServerError::Conflict);
        }
        let (children, mut changes) = build_children(actor, source, &request, user.auth_epoch)?;
        let view = DelegatedRun {
            id: request.id,
            source,
            sequence: request.sequence,
            prompt: request.prompt.clone(),
            is_review: request.is_review,
            children,
        };
        changes.push(change(
            "delegated_runs",
            &key,
            None,
            &StoredRun {
                request,
                owner: actor.actor_id,
                view: view.clone(),
            },
        )?);
        self.store.apply(changes).await?;
        Ok(view)
    }
    async fn delegated_runs(
        &self,
        actor: &Principal,
        source: SessionId,
        after: Option<RequestId>,
    ) -> Result<DelegationPage, ServerError> {
        self.checkpoint_access(actor, source, SessionAction::Observe)
            .await?;
        let cursor = after.map(|id| format!("{source}-{id}"));
        let page = self
            .store
            .list_prefix(
                "delegated_runs",
                &format!("{source}-"),
                cursor.as_deref(),
                25,
            )
            .await?;
        let mut items = Vec::new();
        for doc in page.documents {
            let run: StoredRun =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if run.owner == actor.actor_id {
                items.push(run.view);
            }
        }
        let next = page.next.and_then(|_| items.last().map(|run| run.id));
        Ok(DelegationPage { items, next })
    }
    async fn child_outcome(
        &self,
        event: &gatehouse_wire::EventEnvelope,
    ) -> Result<Option<Change>, ServerError> {
        use gatehouse_wire::HarnessEvent;
        let HarnessEvent::TurnCompleted {
            turn_id,
            is_success,
            summary,
        } = &event.event
        else {
            return Ok(None);
        };
        let Some(doc) = self
            .store
            .get("delegation_children", &event.session_id.to_string())
            .await?
        else {
            return Ok(None);
        };
        let (source, run, turn): (SessionId, RequestId, TurnId) =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if turn != *turn_id {
            return Ok(None);
        }
        child_status_change(
            self,
            source,
            run,
            event.session_id,
            if *is_success {
                ChildStatus::Completed
            } else {
                ChildStatus::Failed
            },
            summary.as_ref().map(|s| s.chars().take(1200).collect()),
        )
        .await
    }
}
pub(super) async fn child_status_change(
    server: &Gatehouse,
    source: SessionId,
    run: RequestId,
    session: SessionId,
    status: ChildStatus,
    detail: Option<String>,
) -> Result<Option<Change>, ServerError> {
    let id = format!("{source}-{run}");
    let (doc, mut record): (_, StoredRun) = server.document("delegated_runs", &id).await?;
    let child = record
        .view
        .children
        .iter_mut()
        .find(|child| child.session_id == session)
        .ok_or(ServerError::Unavailable)?;
    if matches!(child.status, ChildStatus::Completed | ChildStatus::Failed)
        || child.status == status
    {
        return Ok(None);
    }
    child.status = status;
    child.detail = detail;
    Ok(Some(change(
        "delegated_runs",
        &id,
        Some(doc.revision),
        &record,
    )?))
}
