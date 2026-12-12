use axum::{
    extract::FromRequestParts,
    http::{HeaderMap, header, request::Parts},
};
use mochiba_accounts::ApiTokens;
use mochiba_state::{Gatehouse, Principal, ServerError, digest};

pub struct Actor(pub Principal);

impl FromRequestParts<Gatehouse> for Actor {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Gatehouse,
    ) -> Result<Self, ServerError> {
        let token = credential(&parts.headers)?;
        server.authenticate(token).await.map(noted).map(Self)
    }
}

/// Authenticated actor for long-lived streams; retains only the SHA-256 token digest.
pub struct StreamActor {
    pub principal: Principal,
    pub token_digest: String,
}

impl FromRequestParts<Gatehouse> for StreamActor {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Gatehouse,
    ) -> Result<Self, ServerError> {
        let secret = credential(&parts.headers)?;
        if secret.len() < 32 || secret.len() > 256 {
            return Err(ServerError::Unauthenticated);
        }
        let token_digest = digest(secret.as_bytes());
        let principal = noted(server.authenticate_digest(&token_digest).await?);
        Ok(Self {
            principal,
            token_digest,
        })
    }
}

pub struct BrowserActor(pub Principal);

impl FromRequestParts<Gatehouse> for BrowserActor {
    type Rejection = ServerError;

    async fn from_request_parts(
        parts: &mut Parts,
        server: &Gatehouse,
    ) -> Result<Self, ServerError> {
        server
            .authenticate(cookie_token(&parts.headers)?)
            .await
            .map(noted)
            .map(Self)
    }
}

/// Names the authenticated actor on the request's span and its log lines: an id, never a name.
fn noted(principal: Principal) -> Principal {
    gatehouse_trace_context::note_actor(&principal.actor_id.to_string());
    principal
}

pub fn credential(headers: &HeaderMap) -> Result<&str, ServerError> {
    if let Some(header) = headers.get(header::AUTHORIZATION) {
        return header
            .to_str()
            .ok()
            .and_then(|value| value.strip_prefix("Bearer "))
            .ok_or(ServerError::Unauthenticated);
    }
    cookie_token(headers)
}

pub fn cookie_token(headers: &HeaderMap) -> Result<&str, ServerError> {
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|v| v.trim().strip_prefix("gh_session="));
    let value = values.next().ok_or(ServerError::Unauthenticated)?;
    if values.next().is_some() || value.len() != 64 || !value.bytes().all(|v| v.is_ascii_hexdigit())
    {
        return Err(ServerError::Unauthenticated);
    }
    Ok(value)
}
