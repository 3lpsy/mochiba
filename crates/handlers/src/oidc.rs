use axum::{
    Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
};
use mochiba_accounts::OidcAccounts;
use mochiba_extractors::Actor;
use mochiba_state::{Gatehouse, ServerError};
use serde::Deserialize;
use serde_json::json;

pub async fn begin(State(server): State<Gatehouse>) -> Result<Response, ServerError> {
    let state = server.oidc().ok_or(ServerError::NotFound)?;
    let cookie = mochiba_accounts::mint()?;
    let url = state.begin(&cookie).await?;
    Ok((
        [(
            header::SET_COOKIE,
            format!(
                "gh_oidc={cookie}; Path=/api/v1/oidc; HttpOnly; Secure; SameSite=Lax; Max-Age=600"
            ),
        )],
        Redirect::to(&url),
    )
        .into_response())
}

#[derive(Deserialize)]
pub struct Callback {
    state: String,
    code: String,
}

pub async fn callback(
    State(server): State<Gatehouse>,
    headers: HeaderMap,
    Query(query): Query<Callback>,
) -> Result<Response, ServerError> {
    let token = server
        .oidc_session(&query.state, &query.code, cookie(&headers))
        .await?;
    let response = (
        [(
            header::SET_COOKIE,
            "gh_oidc=; Path=/api/v1/oidc; HttpOnly; Secure; SameSite=Lax; Max-Age=0",
        )],
        Redirect::to("/"),
    )
        .into_response();
    super::browser::session_response(&server, &headers, &token, response)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    issuer: String,
    subject: String,
    user_id: gatehouse_wire::ActorId,
}

/// Links an identity to a user; repeating the same link answers 200 and changes nothing.
pub async fn link(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Json(request): Json<Link>,
) -> Result<Json<serde_json::Value>, ServerError> {
    server
        .link_oidc(&actor, &request.issuer, &request.subject, request.user_id)
        .await?;
    Ok(Json(
        json!({"issuer":request.issuer,"subject":request.subject,"user_id":request.user_id}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    issuer: String,
    subject: String,
}

pub async fn read_link(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(query): Query<Identity>,
) -> Result<Json<serde_json::Value>, ServerError> {
    let user_id = server
        .oidc_link(&actor, &query.issuer, &query.subject)
        .await?
        .ok_or(ServerError::NotFound)?;
    Ok(Json(
        json!({"issuer":query.issuer,"subject":query.subject,"user_id":user_id}),
    ))
}

pub async fn unlink(
    State(server): State<Gatehouse>,
    Actor(actor): Actor,
    Query(query): Query<Identity>,
) -> Result<StatusCode, ServerError> {
    server
        .unlink_oidc(&actor, &query.issuer, &query.subject)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    let mut cookies = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|cookie| cookie.trim().strip_prefix("gh_oidc="));
    let value = cookies.next()?;
    if cookies.next().is_some() {
        None
    } else {
        Some(value)
    }
}
