use axum::{Json, extract::State};
use mochiba_accounts::{Login, UserAccounts};
use mochiba_state::{Gatehouse, ServerError};
use serde_json::{Value, json};

pub async fn login(
    State(server): State<Gatehouse>,
    Json(request): Json<Login>,
) -> Result<Json<Value>, ServerError> {
    Ok(Json(json!({"token":server.login(request).await?})))
}
