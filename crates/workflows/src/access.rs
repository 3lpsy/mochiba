use super::model::{Record, Run};
use gatehouse_wire::{ProfileId, SessionAction, SessionId};
use mochiba_accounts::User;
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};
use mochiba_workers::WorkerLeases as _;
use wire_workflows::WorkflowTarget;

pub(super) async fn workflow_source(
    server: &Gatehouse,
    actor: &Principal,
    id: SessionId,
) -> Result<SessionRecord, ServerError> {
    let session = server.session(actor, &id.to_string()).await?.value;
    if !actor.is_profile_allowed(session.start.request.profile_id)
        || !actor.is_target_allowed(&session.start.request.execution)
    {
        return Err(ServerError::Forbidden);
    }
    Ok(session)
}

pub(super) async fn workflow_access(
    server: &Gatehouse,
    actor: &Principal,
    record: &Record,
) -> Result<SessionRecord, ServerError> {
    if actor.actor_id != record.grant.actor_id {
        return Err(ServerError::NotFound);
    }
    workflow_source(server, actor, record.definition.source_session).await
}

pub(super) async fn workflow_launch_access(
    server: &Gatehouse,
    actor: &Principal,
    record: &Record,
) -> Result<SessionRecord, ServerError> {
    let source = workflow_access(server, actor, record).await?;
    let profile_id: ProfileId = source.start.request.profile_id;
    let (_, profile): (_, mochiba_state::Profile) =
        server.document("profiles", &profile_id.to_string()).await?;
    let actions = &source.start.request.allowed_actions;
    if !profile.enabled
        || !actions.contains(&SessionAction::SendInput)
        || !profile.allowed_actions.contains(&SessionAction::SendInput)
    {
        return Err(ServerError::Forbidden);
    }
    if record.definition.target != WorkflowTarget::Thread
        && (!actions.contains(&SessionAction::Start)
            || !profile.allowed_actions.contains(&SessionAction::Start)
            || !actions.contains(&SessionAction::Terminate)
            || !profile.allowed_actions.contains(&SessionAction::Terminate))
    {
        return Err(ServerError::Forbidden);
    }
    if let WorkflowTarget::WorkerTemplate { template_id } = &record.definition.target {
        server
            .ensure_workflow_template(actor, template_id, profile_id)
            .await?;
    }
    Ok(source)
}

pub(super) async fn workflow_principal(
    server: &Gatehouse,
    record: &Record,
    run: Option<&Run>,
) -> Result<Principal, ServerError> {
    let (_, user): (_, User) = server
        .document("users", &record.grant.actor_id.to_string())
        .await?;
    if !user.enabled {
        return Err(ServerError::Forbidden);
    }
    let mut permission = restricted(&record.grant, &user.principal)?;
    if let Some(run) = run {
        permission = restricted(&permission, &run.grant)?;
    }
    workflow_launch_access(server, &permission, record).await?;
    Ok(permission)
}

pub(super) fn restricted(a: &Principal, b: &Principal) -> Result<Principal, ServerError> {
    if a.actor_id != b.actor_id {
        return Err(ServerError::Forbidden);
    }
    if a.is_admin {
        return Ok(b.clone());
    }
    if b.is_admin {
        return Ok(a.clone());
    }
    Ok(Principal {
        actor_id: a.actor_id,
        is_admin: false,
        profiles: a.profiles.intersection(&b.profiles).copied().collect(),
        targets: a.targets.intersection(&b.targets).cloned().collect(),
    })
}
