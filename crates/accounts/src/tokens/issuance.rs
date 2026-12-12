use super::{IssueToken, Token, mint};
use crate::User;
use mochiba_state::{Gatehouse, Principal, ServerError, change, digest, now};

pub(crate) async fn issue_token_at_epoch(
    server: &Gatehouse,
    actor: &Principal,
    request: IssueToken,
    expected_target_epoch: u64,
) -> Result<String, ServerError> {
    issue_scoped_token(server, actor, request, true, Some(expected_target_epoch)).await
}

pub(crate) async fn issue_browser_token_at_epoch(
    server: &Gatehouse,
    actor: &Principal,
    request: IssueToken,
    epoch: u64,
) -> Result<String, ServerError> {
    issue_scoped_token(server, actor, request, false, Some(epoch)).await
}

pub(super) async fn issue_scoped_token(
    server: &Gatehouse,
    actor: &Principal,
    request: IssueToken,
    is_api: bool,
    expected_epoch: Option<u64>,
) -> Result<String, ServerError> {
    if request.expires_at <= now() || request.expires_at > now() + 31 * 86400 {
        return Err(ServerError::Invalid);
    }
    request.principal.ensure_valid()?;
    if !actor.is_admin
        && (request.principal.actor_id != actor.actor_id
            || request.principal.is_admin
            || !request.principal.profiles.is_subset(&actor.profiles)
            || !request.principal.targets.is_subset(&actor.targets))
    {
        return Err(ServerError::Forbidden);
    }
    let (_, user): (_, User) = server
        .document("users", &request.principal.actor_id.to_string())
        .await?;
    if !user.enabled {
        return Err(ServerError::Forbidden);
    }
    if expected_epoch.is_some_and(|epoch| epoch != user.auth_epoch) {
        return Err(ServerError::Unauthenticated);
    }
    let secret = mint()?;
    let id = digest(secret.as_bytes());
    let token = Token {
        auth_epoch: user.auth_epoch,
        is_browser: !is_api,
        principal: request.principal,
        expires_at: request.expires_at,
        revoked: false,
        is_service: false,
        label: None,
    };
    let mut changes = vec![change("tokens", &id, None, &token)?];
    if is_api {
        changes.push(change(
            "api_tokens",
            &format!("{}:{id}", token.principal.actor_id),
            None,
            &id,
        )?);
    }
    server.store.apply(changes).await?;
    Ok(secret)
}

pub(crate) async fn issue_browser_token(
    server: &Gatehouse,
    actor: &Principal,
    request: IssueToken,
) -> Result<String, ServerError> {
    issue_scoped_token(server, actor, request, false, None).await
}
