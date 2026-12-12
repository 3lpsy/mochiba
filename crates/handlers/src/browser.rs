use axum::{
    Json,
    extract::State,
    http::{HeaderMap, header},
    response::{IntoResponse, Response},
};
use mochiba_accounts::Login;
use mochiba_accounts::{ApiTokens, UserAccounts};
use mochiba_extractors::{
    BrowserActor,
    browser::{csrf, ensure_origin, is_secure_cookie},
    cookie_token,
};
use mochiba_state::{Gatehouse, ServerError};
use serde_json::json;

pub async fn login(
    State(server): State<Gatehouse>,
    headers: HeaderMap,
    Json(request): Json<Login>,
) -> Result<Response, ServerError> {
    ensure_origin(&server, &headers)?;
    let token = server.login(request).await?;
    session_response(
        &server,
        &headers,
        &token,
        Json(json!({"authenticated":true})).into_response(),
    )
}
pub(crate) fn session_response(
    server: &Gatehouse,
    headers: &HeaderMap,
    token: &str,
    mut response: Response,
) -> Result<Response, ServerError> {
    let secure = if is_secure_cookie(server, headers) {
        "; Secure"
    } else {
        ""
    };
    let cookie =
        format!("gh_session={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=3600{secure}");
    response.headers_mut().append(
        header::SET_COOKIE,
        cookie.parse().map_err(|_| ServerError::Invalid)?,
    );
    Ok(response)
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn me(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
    headers: HeaderMap,
) -> Result<Json<serde_json::Value>, ServerError> {
    Ok(Json(
        json!({"principal":actor,"csrf_token":csrf(cookie_token(&headers)?),"rum":server.rum}),
    ))
}

pub async fn logout(
    State(server): State<Gatehouse>,
    BrowserActor(actor): BrowserActor,
    headers: HeaderMap,
) -> Result<Response, ServerError> {
    server
        .revoke_token(
            &actor,
            &mochiba_state::service::digest(cookie_token(&headers)?.as_bytes()),
        )
        .await?;
    let mut response = Json(json!({"authenticated":false})).into_response();
    let secure = if is_secure_cookie(&server, &headers) {
        "; Secure"
    } else {
        ""
    };
    response.headers_mut().insert(
        header::SET_COOKIE,
        format!("gh_session=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0{secure}")
            .parse()
            .map_err(|_| ServerError::Invalid)?,
    );
    Ok(response)
}

#[expect(clippy::unused_async, reason = "Axum handlers return futures")]
pub async fn config(State(server): State<Gatehouse>) -> Json<serde_json::Value> {
    Json(json!({"local_login": server.is_local_login_enabled, "oidc": server.oidc().is_some()}))
}
