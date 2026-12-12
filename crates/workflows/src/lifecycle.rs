use gatehouse_store::Document;
use gatehouse_wire::{ActorId, SessionId};
use mochiba_conversations::ConversationEnding as _;
use mochiba_state::{Gatehouse, Principal, ServerError};
use mochiba_workers::WorkerLeases as _;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Cleanup {
    pub after: u64,
    pub grant: Principal,
    pub owner: ActorId,
    pub session: SessionId,
    pub is_template: bool,
}
pub(super) async fn cleanup_workflow(server: &Gatehouse, row: Document) -> Result<(), ServerError> {
    let cleanup: Cleanup =
        serde_json::from_value(row.value.clone()).map_err(|_| ServerError::Unavailable)?;
    if mochiba_state::service::now() < cleanup.after {
        return Ok(());
    }
    if server
        .store
        .get("sessions", &cleanup.session.to_string())
        .await?
        .is_some()
    {
        let (_, session): (_, mochiba_state::SessionRecord) = server
            .document("sessions", &cleanup.session.to_string())
            .await?;
        if session.owner_id != cleanup.owner {
            return Err(ServerError::Forbidden);
        }
        // Cleanup can relinquish only the service-created session recorded in this private job.
        let actor = &cleanup.grant;
        if !matches!(
            session.status.as_str(),
            "completed" | "stopped" | "failed" | "reconciliation_required"
        ) {
            match server.end_session(actor, session.id).await {
                Ok(ending) if ending.status == "ended" => {}
                Ok(_) if !cleanup.is_template => return Ok(()),
                Err(e) if !cleanup.is_template => return Err(e),
                _ => {}
            }
        }
    }
    if cleanup.is_template {
        let actor = Principal {
            actor_id: cleanup.owner,
            is_admin: false,
            profiles: std::collections::BTreeSet::default(),
            targets: std::collections::BTreeSet::default(),
        };
        match server
            .release_worker(&actor, cleanup.session.as_uuid())
            .await
        {
            Ok(_) | Err(ServerError::NotFound) => {}
            Err(e) => return Err(e),
        }
    }
    server
        .store
        .apply(vec![super::definitions::remove(row)])
        .await?;
    Ok(())
}
