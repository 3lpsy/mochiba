//! Session command validation, ownership, action grants, and image preview checks.

use gatehouse_wire::{CommandEnvelope, EnsureValid, MessageAttachment};
use mochiba_conversations::{ConversationCommands as _, ConversationControlGuard as _};
use mochiba_providers::ProviderLaunch as _;
use mochiba_session_attachments::SessionAttachments as _;
use mochiba_session_images::Images as _;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};
use mochiba_workspaces::WorkspaceBindings as _;

pub(super) async fn authorize_command(
    server: &Gatehouse,
    actor: &Principal,
    envelope: &mut CommandEnvelope,
    attachments: &[MessageAttachment],
) -> Result<SessionRecord, ServerError> {
    envelope.ensure_valid().map_err(|_| ServerError::Invalid)?;
    for att in attachments {
        att.ensure_valid().map_err(|_| ServerError::Invalid)?;
    }
    if actor.actor_id != envelope.actor_id {
        return Err(ServerError::Forbidden);
    }
    let (_, session): (_, SessionRecord) = server
        .document("sessions", &envelope.session_id.to_string())
        .await?;
    ensure_session_command_access(actor, &session)?;
    server
        .ensure_session_workspace_runtime_access(actor, &session)
        .await?;
    server.ensure_active_child(envelope.session_id).await?;
    let action = envelope.command.action();
    let (_, profile): (_, mochiba_state::Profile) = server
        .document("profiles", &session.start.request.profile_id.to_string())
        .await?;
    if !profile.enabled
        || !profile.allowed_actions.contains(&action)
        || !session.start.request.allowed_actions.contains(&action)
    {
        return Err(ServerError::Forbidden);
    }
    if let gatehouse_wire::HarnessCommand::SendRichMessage { images, .. } = &envelope.command {
        for image in images {
            let is_legacy_ok = server
                .ensure_images(actor, envelope.session_id, std::slice::from_ref(image))
                .await
                .is_ok();
            if !is_legacy_ok {
                server
                    .ensure_preview_image(actor, envelope.session_id, image)
                    .await?;
            }
        }
    }
    if let gatehouse_wire::HarnessCommand::SelectModel { model } = &mut envelope.command {
        *model = server.provider_model(actor, &session, model).await?;
    }
    ensure_policy_grant(server, actor, &session, &profile, &envelope.command).await?;
    Ok(session)
}

async fn ensure_policy_grant(
    server: &Gatehouse,
    actor: &Principal,
    session: &SessionRecord,
    profile: &mochiba_state::Profile,
    command: &gatehouse_wire::HarnessCommand,
) -> Result<(), ServerError> {
    if matches!(command, gatehouse_wire::HarnessCommand::SetPlanMode { .. }) {
        server.effective_session_policy(actor, session.id).await?;
    }
    if let gatehouse_wire::HarnessCommand::SetApprovalPolicy { policy } = command
        && (!profile.approval_policies.contains(policy)
            || !(session
                .start
                .request
                .options
                .allowed_approval_policies
                .contains(policy)
                || *policy == session.start.request.options.approval_policy))
    {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

fn ensure_session_command_access(
    actor: &Principal,
    session: &SessionRecord,
) -> Result<(), ServerError> {
    if actor.actor_id != session.owner_id
        || !actor.is_profile_allowed(session.start.request.profile_id)
        || !actor.is_target_allowed(&session.start.request.execution)
    {
        return Err(ServerError::Forbidden);
    }
    if matches!(session.status.as_str(), "completed" | "failed" | "stopped") {
        return Err(ServerError::Conflict);
    }
    Ok(())
}
