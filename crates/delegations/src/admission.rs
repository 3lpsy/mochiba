use super::records::ChildJob;
use gatehouse_conversation::{ChildStatus, DelegateTask, DelegatedChild, ForkCheckpoint};
use gatehouse_store::Change;
use gatehouse_wire::{CommandId, EnsureValid, SessionId, TurnId};
use mochiba_state::{
    Principal, ServerError,
    service::{change, ensure_name, now},
};

pub(super) fn validate_request(request: &DelegateTask) -> Result<(), ServerError> {
    request
        .id
        .ensure_valid()
        .map_err(|_| ServerError::Invalid)?;
    if !(1..=4).contains(&request.targets.len())
        || request.prompt.trim().is_empty()
        || request.prompt.len() > 8192
        || request.prompt.contains('\0')
        || request.sequence == 0
    {
        return Err(ServerError::Invalid);
    }
    for (index, target) in request.targets.iter().enumerate() {
        let has_machine = target.machine_id.is_some();
        let has_template = target.worker_template_id.is_some();
        if has_machine == has_template {
            return Err(ServerError::Invalid);
        }
        if let Some(machine_id) = &target.machine_id {
            ensure_name(machine_id)?;
        }
        if let Some(template_id) = &target.worker_template_id {
            ensure_name(template_id)?;
        }
        if request.targets[..index].iter().any(|prior| {
            (prior.machine_id.is_some() && prior == target)
                || (prior.machine_id.is_some()
                    && prior.machine_id == target.machine_id
                    && prior.workspace_path.as_ref().is_some_and(|a| {
                        target.workspace_path.as_ref().is_some_and(|b| {
                            std::path::Path::new(a).starts_with(b)
                                || std::path::Path::new(b).starts_with(a)
                        })
                    }))
                || (target.workspace_id.is_some() && prior.workspace_id == target.workspace_id)
        }) {
            return Err(ServerError::Invalid);
        }
        if let Some(agent) = &target.agent
            && let Some(account) = &agent.account_id
        {
            ensure_name(account)?;
        }
    }
    Ok(())
}

pub(super) fn build_children(
    actor: &Principal,
    source: SessionId,
    request: &DelegateTask,
    epoch: u64,
) -> Result<(Vec<DelegatedChild>, Vec<Change>), ServerError> {
    let mut children = Vec::new();
    let mut changes = Vec::new();
    for target in &request.targets {
        let id = SessionId::new();
        let fork = ForkCheckpoint {
            destination: id,
            launch_id: CommandId::new(),
            is_review: request.is_review,
            machine_id: target.machine_id.clone().unwrap_or_default(),
            scope: request.scope,
            target: target.agent.clone(),
            workspace_path: target.workspace_path.clone(),
            workspace_id: target.workspace_id.clone(),
        };
        let ttl = if target.worker_template_id.is_some() {
            1_500
        } else {
            900
        };
        let job = ChildJob {
            source,
            sequence: request.sequence,
            run: request.id,
            fork,
            worker_template_id: target.worker_template_id.clone(),
            actor: actor.clone(),
            epoch,
            expires_at: now() + ttl,
            command: CommandId::new(),
            turn: TurnId::new(),
        };
        changes.push(change("delegation_jobs", &id.to_string(), None, &job)?);
        changes.push(change(
            "delegation_job_owners",
            &format!("{}-{id}", actor.actor_id),
            None,
            &id,
        )?);
        changes.push(change(
            "delegation_children",
            &id.to_string(),
            None,
            &(source, request.id, job.turn),
        )?);
        children.push(DelegatedChild {
            session_id: id,
            target: target.clone(),
            status: ChildStatus::Queued,
            detail: None,
        });
    }
    Ok((children, changes))
}
