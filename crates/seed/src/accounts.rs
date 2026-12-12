use crate::{
    SeedError,
    model::{ApiToken, ServiceUser},
};
use mochiba_accounts::{CreateUser, ServiceTokens as _, User, UserAccounts as _};
use mochiba_sessions::{RevocationTrigger, SessionRevocation as _};
use mochiba_state::{Gatehouse, Principal, ServerError};
use orch_runtime::SecretString;

/// Creates or updates a password-less service user. A username never changes, and the
/// bootstrap administrator is never declared, so the seed cannot alter its own rights.
pub(crate) async fn ensure_user(
    server: &Gatehouse,
    admin: &Principal,
    user: &ServiceUser,
) -> Result<bool, SeedError> {
    let id = user.id.to_string();
    let error = |reason: &dyn std::fmt::Display| SeedError::record("user", &id, reason);
    if user.id == admin.actor_id {
        return Err(error(&"the bootstrap administrator cannot be declared"));
    }
    let principal = user.principal();
    let Some(document) = server
        .store
        .get("users", &id)
        .await
        .map_err(|e| error(&e))?
    else {
        server
            .create_user(
                admin,
                CreateUser {
                    principal: principal.clone(),
                    username: user.username.clone(),
                    password: None,
                },
            )
            .await
            .map_err(|e| match e {
                ServerError::UsernameTaken => error(&"its username is taken"),
                e => error(&e),
            })?;
        if !user.enabled {
            let (document, _): (_, User) =
                server.document("users", &id).await.map_err(|e| error(&e))?;
            server
                .set_user(admin, &id, document.revision, principal, false)
                .await
                .map_err(|e| error(&e))?;
        }
        return Ok(true);
    };
    let stored: User = serde_json::from_value(document.value).map_err(|e| error(&e))?;
    if stored.username != user.username {
        return Err(error(&"its username cannot change"));
    }
    let is_same =
        serde_json::to_value(&stored.principal).ok() == serde_json::to_value(&principal).ok();
    if is_same && stored.enabled == user.enabled {
        return Ok(false);
    }
    server
        .set_user(admin, &id, document.revision, principal, user.enabled)
        .await
        .map_err(|e| error(&e))?;
    if !user.enabled {
        server
            .supervise_revocation(admin, RevocationTrigger::UserDisabled { actor_id: user.id })
            .await
            .map_err(|e| error(&e))?;
    }
    Ok(true)
}

/// Reads a token secret before any write; messages never include the value.
pub(crate) fn read_token(token: &ApiToken) -> Result<SecretString, SeedError> {
    let value = crate::files::read_value(&token.value_file, 4096)?;
    if !(32..=256).contains(&value.len()) {
        return Err(SeedError::record(
            "api_token",
            &key(token),
            &"its value must be 32 to 256 characters",
        ));
    }
    Ok(SecretString::new(value))
}

pub(crate) async fn ensure_api_token(
    server: &Gatehouse,
    admin: &Principal,
    token: &ApiToken,
    secret: &SecretString,
) -> Result<bool, SeedError> {
    server
        .ensure_service_token(admin, token.user_id, &token.label, secret.expose_secret())
        .await
        .map_err(|e| {
            let reason = match e {
                ServerError::Conflict => {
                    "its value was used by another token; write a new value".to_owned()
                }
                e => e.to_string(),
            };
            SeedError::record("api_token", &key(token), &reason)
        })
}

fn key(token: &ApiToken) -> String {
    format!("{}:{}", token.user_id, token.label)
}
