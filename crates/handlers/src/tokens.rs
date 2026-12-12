use axum::http::HeaderMap;
use axum::{
    Json,
    extract::{Path, Query, State},
};
use mochiba_accounts::TokenPage;
use mochiba_accounts::{ApiTokens, IssueToken, TokenDelegation, TokenList};
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::{Value, json};

pub async fn issue_token(
    State(server): State<Gatehouse>,
    headers: HeaderMap,
    Json(request): Json<IssueToken>,
) -> Result<Json<Value>, ServerError> {
    let is_browser = !headers.contains_key("authorization");
    let parent = mochiba_extractors::credential(&headers)?;
    let token = server
        .issue_delegated_token(parent, request, is_browser)
        .await?;
    Ok(Json(
        json!({"id":mochiba_state::service::digest(token.as_bytes()),"token":token}),
    ))
}

pub async fn revoke_token(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Path(id): Path<String>,
) -> Result<Json<Value>, ServerError> {
    server.revoke_token(&actor, &id).await?;
    Ok(Json(json!({"revoked":true})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    after: Option<String>,
    limit: Option<u64>,
}

pub async fn list(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(page): Query<Page>,
) -> Result<Json<TokenPage>, ServerError> {
    Ok(Json(
        server
            .api_tokens(&actor, page.after.as_deref(), page.limit.unwrap_or(50))
            .await?,
    ))
}
