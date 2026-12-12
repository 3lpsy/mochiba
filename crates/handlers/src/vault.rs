use axum::{
    Json,
    extract::{Path, State},
};
use gatehouse_vault::{Access, CredentialMetadata, Team, UseGrant};
use mochiba_extractors::Actor;
use mochiba_sessions::{RevocationTrigger, SessionRevocation as _};
use mochiba_state::{Gatehouse, Revision, ServerError, service::now};
use serde::Deserialize;
use serde_json::{Value, json};

fn access(actor: &mochiba_state::Principal) -> Access {
    Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PutCredential {
    expected_revision: Option<u64>,
    metadata: CredentialMetadata,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    value: String,
}

pub async fn store(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<PutCredential>,
) -> Result<Json<Value>, ServerError> {
    if id != request.metadata.id {
        return Err(ServerError::Invalid);
    }
    let is_update = request.expected_revision.is_some();
    let record = server
        .vault()?
        .put_from(
            access(&actor),
            request.metadata,
            orch_runtime::SecretString::new(request.value),
            request.source,
            request.expected_revision,
        )
        .await?;
    if !record.metadata.is_active || is_update {
        server
            .supervise_revocation(
                &actor,
                RevocationTrigger::CredentialDeactivated {
                    credential_id: &record.metadata.id,
                },
            )
            .await?;
    }
    Ok(Json(json!(record)))
}

pub async fn sources(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(
        server.vault()?.available_sources(access(&actor)).await?
    )))
}

pub async fn metadata(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(server.vault()?.get(access(&actor), &id).await?)))
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(server.vault()?.list(access(&actor)).await?)))
}

pub async fn grant(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<UseGrant>>,
) -> Result<Json<Value>, ServerError> {
    let should_supervise = !request.value.is_active
        || request
            .value
            .expires_at_unix_seconds
            .is_some_and(|expiry| expiry <= now());
    let record = server
        .vault()?
        .grant(
            access(&actor),
            &id,
            request.value,
            request.expected_revision.ok_or(ServerError::Invalid)?,
        )
        .await?;
    if should_supervise {
        server
            .supervise_revocation(
                &actor,
                RevocationTrigger::GrantRevoked { credential_id: &id },
            )
            .await?;
    }
    Ok(Json(json!(record)))
}

pub async fn active(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<bool>>,
) -> Result<Json<Value>, ServerError> {
    let record = server
        .vault()?
        .set_active(
            access(&actor),
            &id,
            request.value,
            request.expected_revision.ok_or(ServerError::Invalid)?,
        )
        .await?;
    // A narrowed policy ends the sessions it no longer authorizes, as a full PUT does.
    server
        .supervise_revocation(
            &actor,
            RevocationTrigger::CredentialDeactivated { credential_id: &id },
        )
        .await?;
    Ok(Json(json!(record)))
}

pub async fn create_team(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(team): Json<Team>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(
        server.vault()?.create_team(access(&actor), team).await?
    )))
}

pub async fn teams(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(server.vault()?.teams(access(&actor)).await?)))
}

/// One team as `{revision, team}`, for members and administrators.
pub async fn team(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(
        server.vault()?.team(access(&actor), &id).await?
    )))
}

pub async fn members(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<std::collections::BTreeSet<gatehouse_wire::ActorId>>>,
) -> Result<Json<Value>, ServerError> {
    let record = server
        .vault()?
        .set_members(
            access(&actor),
            &id,
            request.value,
            request.expected_revision.ok_or(ServerError::Invalid)?,
        )
        .await?;
    server
        .supervise_revocation(&actor, RevocationTrigger::TeamChanged { team_id: &id })
        .await?;
    Ok(Json(json!(record)))
}

pub async fn update_team(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<Team>>,
) -> Result<Json<Value>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    let record = server
        .vault()?
        .update_team(
            access(&actor),
            request.value,
            request.expected_revision.ok_or(ServerError::Invalid)?,
        )
        .await?;
    server
        .supervise_revocation(&actor, RevocationTrigger::TeamChanged { team_id: &id })
        .await?;
    Ok(Json(json!(record)))
}

pub async fn grants(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!(
        server.vault()?.grants(access(&actor), &id).await?
    )))
}

pub async fn update_metadata(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<Revision<CredentialMetadata>>,
) -> Result<Json<Value>, ServerError> {
    if id != request.value.id {
        return Err(ServerError::Invalid);
    }
    let record = server
        .vault()?
        .update_metadata(
            access(&actor),
            request.value,
            request.expected_revision.ok_or(ServerError::Invalid)?,
        )
        .await?;
    // A narrowed policy ends the sessions it no longer authorizes, as a full PUT does.
    server
        .supervise_revocation(
            &actor,
            RevocationTrigger::CredentialDeactivated { credential_id: &id },
        )
        .await?;
    Ok(Json(json!(record)))
}
