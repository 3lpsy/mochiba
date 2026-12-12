use crate::ConversationControlGuard as _;
use gatehouse_wire::SessionId;
use mochiba_providers::{ProviderBindings as _, ProviderLaunch as _};
use mochiba_sessions::SessionAdmission as _;
use mochiba_state::{Gatehouse, Principal, ServerError, SessionRecord};
pub(super) async fn ensure_retained_binding(
    server: &Gatehouse,
    actor: &Principal,
    session: SessionId,
    request: &gatehouse_conversation::SwitchRequest,
) -> Result<(), ServerError> {
    let record = server.session(actor, &session.to_string()).await?.value;
    if record.status != "ready" {
        return Err(ServerError::Conflict);
    }
    ensure_retained_credentials(server, actor, &record).await?;
    if request.target.account_id.is_none() {
        if server
            .store
            .get("session_providers", &session.to_string())
            .await?
            .is_some()
        {
            return Err(ServerError::Forbidden);
        }
        server
            .ensure_unbound_credentials(actor, &record.credential_requests)
            .await?;
        return Ok(());
    }
    let (_, binding): (_, mochiba_providers::SessionProvider) = server
        .document("session_providers", &session.to_string())
        .await?;
    server.ensure_provider_revision(&binding).await?;
    if Some(binding.account_id) != request.target.account_id {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

async fn ensure_retained_credentials(
    server: &Gatehouse,
    actor: &Principal,
    session: &SessionRecord,
) -> Result<(), ServerError> {
    server.effective_session_policy(actor, session.id).await?;
    for request in session
        .credential_requests
        .iter()
        .chain(&session.profile_credential_requests)
    {
        let record = server
            .vault()?
            .get_usable(
                gatehouse_vault::Access {
                    actor_id: actor.actor_id,
                    is_admin: actor.is_admin,
                },
                &request.credential_id,
            )
            .await?;
        let metadata = record.metadata;
        if !metadata
            .allowed_profiles
            .contains(&session.start.request.profile_id)
            || !metadata
                .allowed_harnesses
                .contains(&session.start.request.harness)
            || !metadata
                .allowed_environment_names
                .contains(&request.environment_name)
            || !metadata.allowed_deliveries.iter().any(|delivery| {
                delivery.purpose == request.purpose && delivery.recipient == request.recipient
            })
        {
            return Err(ServerError::Forbidden);
        }
    }
    Ok(())
}
