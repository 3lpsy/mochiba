use axum::{
    Json,
    extract::{Path, Query, State},
};
use gatehouse_wire::SessionId;
use mochiba_conversations::ConversationRecords;
use mochiba_extractors::Actor;
use mochiba_session_links::SessionLineage;
use mochiba_sessions::{SessionAdmission, SessionWorkspace};
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError, SessionRecord};
use mochiba_workers::WorkerAdmission;
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Deserialize)]
pub struct Cursor {
    after: Option<String>,
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(kind): Path<String>,
    Query(cursor): Query<Cursor>,
) -> Result<Json<Value>, ServerError> {
    if !matches!(
        kind.as_str(),
        "sessions" | "profiles" | "machines" | "users"
    ) {
        return Err(ServerError::NotFound);
    }
    if kind == "users" {
        actor.ensure_admin()?;
    }
    let page = server
        .store
        .list_page(&kind, cursor.after.as_deref(), 100)
        .await?;
    let mut items = Vec::new();
    for doc in page.documents {
        let value = match kind.as_str() {
            "users" => {
                let user: mochiba_accounts::User =
                    serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
                Some((
                    None,
                    json!({"principal":user.principal,"username":user.username,"enabled":user.enabled,"has_password":user.is_password_set()}),
                ))
            }
            "sessions" => session(&server, &actor, doc.value).await?,
            "profiles" => profile(&actor, doc.value)?,
            "machines" => machine(&server, &actor, doc.value).await?,
            _ => None,
        };
        if let Some((revision, value)) = value {
            items.push(
                json!({"id":doc.id,"revision":revision.unwrap_or(doc.revision),"value":value}),
            );
        }
    }
    Ok(Json(json!({"items":items,"next":page.next})))
}
fn profile(actor: &Principal, value: Value) -> Result<Option<(Option<u64>, Value)>, ServerError> {
    let profile: Profile =
        serde_json::from_value(value.clone()).map_err(|_| ServerError::Unavailable)?;
    Ok((profile.enabled
        && actor.is_profile_allowed(profile.id)
        && actor.is_target_allowed(&profile.execution))
    .then_some((None, value)))
}

async fn machine(
    server: &Gatehouse,
    actor: &Principal,
    value: Value,
) -> Result<Option<(Option<u64>, Value)>, ServerError> {
    let machine: Machine = serde_json::from_value(value).map_err(|_| ServerError::Unavailable)?;
    if !actor.is_profile_allowed(machine.profile_id)
        || !server.is_general_worker(&machine, actor).await?
    {
        return Ok(None);
    }
    let (_, profile): (_, Profile) = server
        .document("profiles", &machine.profile_id.to_string())
        .await?;
    if !profile.enabled || !actor.is_target_allowed(&profile.execution) {
        return Ok(None);
    }
    let shared_storage_ids: Vec<&str> = machine
        .shared_storage_roots
        .keys()
        .map(String::as_str)
        .collect();
    Ok(Some((
        None,
        json!({"id":machine.id,"profile_id":machine.profile_id,"is_revoked":machine.is_revoked,"is_draining":machine.is_draining,"last_heartbeat":machine.last_heartbeat,"capacity":machine.capacity,"capabilities":machine.capabilities,"runtime_backend":machine.runtime_backend,"runtime_report":machine.runtime_report,"workspace_git_origins":machine.workspace_git_origins,"is_workspace_git_credentials_available":machine.is_workspace_git_credentials_available,"is_workspace_git_ssh_known_hosts_available":machine.is_workspace_git_ssh_known_hosts_available,"supports_staged_git_workspaces":machine.supports_staged_git_workspaces,"shared_storage_ids":shared_storage_ids}),
    )))
}

/// Normalizes a root or switched child session to its visible root catalog document.
pub async fn project_session(
    server: &Gatehouse,
    actor: &Principal,
    session_id: SessionId,
) -> Result<Option<Value>, ServerError> {
    let root = server
        .conversation_id(session_id)
        .await?
        .unwrap_or(session_id);
    let Some(doc) = server.store.get("sessions", &root.to_string()).await? else {
        return Ok(None);
    };
    let Some((revision, value)) = project_root_session(server, actor, doc.value).await? else {
        return Ok(None);
    };
    Ok(Some(json!({
        "id": doc.id,
        "revision": revision.unwrap_or(doc.revision),
        "value": value,
    })))
}

async fn session(
    server: &Gatehouse,
    actor: &Principal,
    value: Value,
) -> Result<Option<(Option<u64>, Value)>, ServerError> {
    project_root_session(server, actor, value).await
}

async fn project_root_session(
    server: &Gatehouse,
    actor: &Principal,
    value: Value,
) -> Result<Option<(Option<u64>, Value)>, ServerError> {
    let session: SessionRecord =
        serde_json::from_value(value).map_err(|_| ServerError::Unavailable)?;
    if session.owner_id != actor.actor_id {
        return Ok(None);
    }
    let root = session.id;
    let mut session = session;
    if let Some(conversation_id) = server.conversation_id(root).await? {
        if conversation_id != root {
            return Ok(None);
        }
        let conversation = match server.conversation(actor, root).await {
            Ok(conversation) => conversation,
            Err(ServerError::NotFound | ServerError::Forbidden) => return Ok(None),
            Err(error) => return Err(error),
        };
        if conversation.active_session_id != root {
            session = match server
                .session(actor, &conversation.active_session_id.to_string())
                .await
            {
                Ok(active) => active.value,
                Err(ServerError::NotFound | ServerError::Forbidden) => return Ok(None),
                Err(error) => return Err(error),
            };
        }
    }
    let metadata = server
        .store
        .get("session_metadata", &root.to_string())
        .await?;
    let revision = metadata.as_ref().map_or(0, |doc| doc.revision);
    let metadata: super::metadata::Metadata = metadata
        .map(|doc| serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable))
        .transpose()?
        .unwrap_or_default();
    let end_status = server
        .store
        .get("session_endings", &root.to_string())
        .await?
        .map(|row| match row.value["status"].as_str() {
            Some(status @ ("ending" | "ended" | "retry_required")) => Ok(status.to_owned()),
            _ => Err(ServerError::Unavailable),
        })
        .transpose()?;
    let workspace_label = match server
        .session_workspace(actor, &session.id.to_string())
        .await
    {
        Ok(workspace) => workspace.map(|row| row.value.label),
        Err(ServerError::NotFound | ServerError::Forbidden) => None,
        Err(error) => return Err(error),
    };
    Ok(Some((
        Some(revision),
        json!({"id":root,"owner_id":session.owner_id,"machine_id":session.machine_id,"profile_id":session.start.request.profile_id,"harness":session.start.request.harness,"workspace":session.start.request.workspace,"workspace_label":workspace_label,"status":session.status,"last_sequence":session.last_sequence,"end_status":end_status,"title":metadata.title,"archived":metadata.archived,"section":metadata.section,"project":metadata.project,"parent_session_id":session.parent_session_id,"spawn_depth":session.spawn_depth,"spawned_by_agent":session.spawned_by_agent}),
    )))
}
