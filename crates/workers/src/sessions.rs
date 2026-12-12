use mochiba_agent_tools_store::AgentToolTokens as _;
use mochiba_state::{
    Gatehouse, ServerError, SessionRecord,
    streams::{CatalogSignal, SessionSignal},
};
use wire_workers::WorkerLease;

pub(super) async fn detach_worker_sessions(
    server: &Gatehouse,
    lease: &WorkerLease,
) -> Result<(), ServerError> {
    if let Some(id) = lease.session_id {
        if let Some(document) = server.store.get("sessions", &id.to_string()).await? {
            detach_worker_session(server, document, &lease.machine_id).await?;
        }
        return Ok(());
    }
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("sessions", after.as_deref(), 100)
            .await?;
        for document in page.documents {
            detach_worker_session(server, document, &lease.machine_id).await?;
        }
        after = page.next;
        if after.is_none() {
            return Ok(());
        }
    }
}

async fn detach_worker_session(
    server: &Gatehouse,
    document: gatehouse_store::Document,
    machine_id: &str,
) -> Result<(), ServerError> {
    let mut session: SessionRecord =
        serde_json::from_value(document.value).map_err(|_| ServerError::Unavailable)?;
    if session.machine_id == machine_id
        && !matches!(
            session.status.as_str(),
            "reconciliation_required" | "completed" | "stopped" | "failed"
        )
    {
        session.status = "reconciliation_required".into();
        server
            .save("sessions", &document.id, Some(document.revision), &session)
            .await?;
        server.streams.publish_session(
            session.id,
            SessionSignal::Status {
                status: session.status,
                failure_reason: session.failure_reason,
                last_sequence: session.last_sequence,
                end_status: None,
            },
        );
        server.streams.publish_catalog(
            session.owner_id,
            CatalogSignal::Upsert {
                session_id: session.id,
            },
        );
        let _ = server.revoke_session_tool_tokens(session.id).await;
        server.revoke_session_previews(session.id).await;
    }
    Ok(())
}
