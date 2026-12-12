use axum::{Json, extract::State};
use gatehouse_wire::{MyAccount, UserPreferences, UserPreferencesRecord};
use mochiba_accounts::AccountPreferences;
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, Principal, Revision, ServerError};

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn me(Actor(actor): Actor) -> Result<Json<Principal>, ServerError> {
    Ok(Json(actor))
}

pub async fn account(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<MyAccount>, ServerError> {
    Ok(Json(server.my_account(&actor).await?))
}

pub async fn preferences(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
) -> Result<Json<UserPreferencesRecord>, ServerError> {
    Ok(Json(server.user_preferences(&actor).await?))
}

pub async fn update_preferences(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<Revision<UserPreferences>>,
) -> Result<Json<UserPreferencesRecord>, ServerError> {
    Ok(Json(
        server
            .set_user_preferences(&actor, request.expected_revision, request.value)
            .await?,
    ))
}
