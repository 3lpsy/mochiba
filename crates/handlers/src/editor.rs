use axum::{
    Json,
    extract::{Path, State},
    http::HeaderMap,
};
use mochiba_editor::{EditorAccess, EditorStreams};
use mochiba_extractors::Actor;
use mochiba_state::editor::Lease;
use mochiba_state::{Gatehouse, ServerError};
use std::sync::Arc;

pub async fn launch(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    headers: HeaderMap,
    Path(id): Path<gatehouse_wire::SessionId>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let (session, machine) = server.ensure_editor_access(&actor, id).await?;
    let origin = server.editor_origin().ok_or(ServerError::Unavailable)?;
    let parent = mochiba_extractors::credential(&headers)?;
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| ServerError::Unavailable)?;
    let token = hex::encode(random);
    let lease = Arc::new(Lease {
        actor: actor.actor_id,
        session: session.id,
        machine: machine.id,
        connection: machine.connection_id.ok_or(ServerError::Unavailable)?,
        parent: orch_runtime::SecretString::new(parent),
        capability: orch_runtime::SecretString::new(&token),
        expires: mochiba_state::service::now() + 86400,
    });
    let key = mochiba_state::service::digest(token.as_bytes());
    let mut hub = server.editors.lock().await;
    hub.leases
        .retain(|_, lease| lease.expires > mochiba_state::service::now());
    if let Some(existing) = hub
        .leases
        .values()
        .find(|current| {
            current.actor == lease.actor
                && current.session == lease.session
                && current.connection == lease.connection
                && current.machine == lease.machine
                && current.parent == lease.parent
        })
        .cloned()
    {
        drop(hub);
        drop(server.editor_stream(existing.clone()).await?);
        return Ok(Json(
            serde_json::json!({"url":format!("{origin}/e/{}/",existing.capability.expose_secret()),"expires_at":existing.expires}),
        ));
    }
    if hub.leases.len() >= 256 {
        return Err(ServerError::Unavailable);
    }
    hub.leases.insert(key.clone(), lease.clone());
    drop(hub);
    // Register first so an old authentication lease cannot stop a newly authorized launch.
    if let Err(error) = server.editor_stream(lease.clone()).await {
        server.editors.lock().await.leases.remove(&key);
        return Err(error);
    }
    let watcher = server.clone();
    server.http.spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            if watcher.ensure_editor_lease(&lease).await.is_err() {
                watcher.editors.lock().await.leases.remove(&key);
                if watcher.ensure_unused_editor_stopped(&lease).await {
                    break;
                }
            }
        }
    })?;
    Ok(Json(
        serde_json::json!({"url":format!("{origin}/e/{token}/"),"expires_at":mochiba_state::service::now()+86400}),
    ))
}
