use axum::{
    Json,
    extract::{Path, Query, State},
};
use mochiba_accounts::{CreateUser, PasswordChange, UserAccounts};
use mochiba_extractors::Actor;
use mochiba_sessions::{RevocationTrigger, SessionRevocation as _};
use mochiba_state::{Gatehouse, Principal, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn create_user(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<CreateUser>,
) -> Result<Json<Value>, ServerError> {
    let id = request.principal.actor_id.to_string();
    server.create_user(&actor, request).await?;
    user_view(&server, &id).await
}

pub async fn read(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    user_view(&server, &id).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByUsername {
    username: String,
}

/// Finds an account by username, so a client can adopt one it no longer knows the id of.
pub async fn find(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(query): Query<ByUsername>,
) -> Result<Json<Value>, ServerError> {
    actor.ensure_admin()?;
    mochiba_state::ensure_name(&query.username)?;
    let (_, id): (_, String) = server.document("usernames", &query.username).await?;
    user_view(&server, &id).await
}

/// The account as administrators read it; create and update answer the same shape.
async fn user_view(server: &Gatehouse, id: &str) -> Result<Json<Value>, ServerError> {
    let (document, user): (_, mochiba_accounts::User) = server.document("users", id).await?;
    Ok(Json(json!({
        "id": id, "revision": document.revision, "principal": user.principal,
        "username": user.username, "enabled": user.enabled,
        "has_password": user.is_password_set(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateUser {
    expected_revision: u64,
    principal: Principal,
    enabled: bool,
}

pub async fn update(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<UpdateUser>,
) -> Result<Json<Value>, ServerError> {
    let target_actor_id = request.principal.actor_id;
    let enabled = request.enabled;
    server
        .set_user(
            &actor,
            &id,
            request.expected_revision,
            request.principal,
            enabled,
        )
        .await?;
    if !enabled {
        server
            .supervise_revocation(
                &actor,
                RevocationTrigger::UserDisabled {
                    actor_id: target_actor_id,
                },
            )
            .await?;
    }
    user_view(&server, &id).await
}

pub async fn password(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
    Json(request): Json<mochiba_accounts::ChangePassword>,
) -> Result<Json<Value>, ServerError> {
    server.change_password(&actor, &id, request).await?;
    Ok(Json(
        json!({"changed":true,"requires_login":id==actor.actor_id.to_string()}),
    ))
}
