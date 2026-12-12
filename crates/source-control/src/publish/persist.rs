use crate::{connections::list_dynamic_connections, forge_error};
use gatehouse_wire::{
    ActorId, EnsureValid, ForgeKind, ForgePermission, ProfileId, PublishRepositoryRequest,
    SessionId, canonical_git_repository, is_git_oid, is_git_ref,
};
use mochiba_forge::{CreateRepoParams, create_remote_repository, is_valid_repo_segment};
use mochiba_state::{
    Gatehouse, Principal, ServerError, SessionPublishedRepo, StoredGitConnection, service::now,
};
use std::collections::BTreeSet;
use url::Url;

pub(super) async fn persist_session_repo_link(
    server: &Gatehouse,
    actor_id: ActorId,
    session: SessionId,
    profile_id: ProfileId,
    repository: &str,
) -> Result<(), ServerError> {
    let key = session.to_string();
    let _guard = server.mutation.lock().await;
    let existing = server.store.get("session_published_repos", &key).await?;
    let rev = existing.map(|d| d.revision);
    server
        .save(
            "session_published_repos",
            &key,
            rev,
            &SessionPublishedRepo {
                actor_id,
                profile_id,
                repository: repository.to_owned(),
            },
        )
        .await
}

pub(super) async fn maybe_create_connection(
    server: &Gatehouse,
    actor: &Principal,
    profile_id: ProfileId,
    request: &PublishRepositoryRequest,
    clone_url: &str,
    api_url: Option<String>,
) -> Result<Option<String>, ServerError> {
    let _guard = server.mutation.lock().await;
    if server
        .forges
        .connection(actor.actor_id, profile_id, clone_url)
        .is_some()
    {
        return Ok(None);
    }
    let existing = list_dynamic_connections(server).await?;
    if let Some((_, found)) = existing.into_iter().find(|(_, row)| {
        row.actor == actor.actor_id && row.profile == profile_id && row.repository == clone_url
    }) {
        return Ok(Some(found.id));
    }
    let id = format!("pub-{}", request.request_id);
    let label = request
        .name
        .as_deref()
        .map_or_else(|| clone_url.to_owned(), str::to_owned);
    let permissions = if request.kind == ForgeKind::Git {
        BTreeSet::from([ForgePermission::Push])
    } else {
        BTreeSet::from([
            ForgePermission::Read,
            ForgePermission::Open,
            ForgePermission::Push,
            ForgePermission::Review,
        ])
    };
    let ts = now();
    let stored = StoredGitConnection {
        id: id.clone(),
        label,
        kind: request.kind,
        repository: clone_url.to_owned(),
        api: api_url,
        actor: actor.actor_id,
        profile: profile_id,
        permissions,
        api_credential_id: request.api_credential_id.clone(),
        push_credential_id: request
            .push_credential_id
            .clone()
            .or_else(|| request.api_credential_id.clone()),
        push_username: request.push_username.clone(),
        api_username: None,
        reviewer_id: None,
        enabled: true,
        created_at: ts,
        updated_at: ts,
    };
    server.save("git_connections", &id, None, &stored).await?;
    Ok(Some(id))
}

pub(super) fn validate_publish_request(
    request: &PublishRepositoryRequest,
) -> Result<(), ServerError> {
    if request.request_id.ensure_valid().is_err()
        || !is_git_ref(&request.branch)
        || request.branch == "HEAD"
        || request.branch.starts_with("refs/")
        || !is_git_oid(&request.head)
    {
        return Err(ServerError::Invalid);
    }
    if let Some(user) = request.push_username.as_deref()
        && (user.is_empty()
            || user.len() > 256
            || user.contains(':')
            || user.chars().any(char::is_control))
    {
        return Err(ServerError::Invalid);
    }
    if request.kind == ForgeKind::Git {
        if request.api_base.is_some()
            || request.api_credential_id.is_some()
            || request.repository.is_none()
            || request.push_credential_id.is_none()
        {
            return Err(ServerError::Invalid);
        }
    } else {
        let name = request.name.as_deref().ok_or(ServerError::Invalid)?;
        if request.api_base.is_none()
            || request.api_credential_id.is_none()
            || request.repository.is_some()
            || !is_valid_repo_segment(name)
        {
            return Err(ServerError::Invalid);
        }
        if let Some(owner) = request.owner.as_deref()
            && !is_valid_repo_segment(owner)
        {
            return Err(ServerError::Invalid);
        }
    }
    Ok(())
}

pub(super) async fn resolve_or_create_remote(
    server: &Gatehouse,
    access: gatehouse_vault::Access,
    profile_id: ProfileId,
    request: &PublishRepositoryRequest,
    remote_started: &mut bool,
) -> Result<(String, Option<String>, Option<String>, Option<Url>), ServerError> {
    if request.kind == ForgeKind::Git {
        let raw = request.repository.as_deref().ok_or(ServerError::Invalid)?;
        let canonical = canonical_git_repository(raw).map_err(|_| ServerError::Invalid)?;
        let parsed = Url::parse(&canonical).map_err(|_| ServerError::Invalid)?;
        if parsed.scheme() != "https" {
            return Err(ServerError::Invalid);
        }
        return Ok((canonical, None, None, None));
    }
    let raw_base = request.api_base.as_deref().ok_or(ServerError::Invalid)?;
    let api_base = Url::parse(raw_base).map_err(|_| ServerError::Invalid)?;
    mochiba_forge::ssrf::validate_https_url(&api_base, &server.git_outbound_policy)
        .map_err(|e| forge_error(&e))?;
    let api_host = api_base.host_str().ok_or(ServerError::Invalid)?;
    let api_cred_id = request
        .api_credential_id
        .as_deref()
        .ok_or(ServerError::Invalid)?;
    let api_token = server
        .vault()?
        .resolve_forge_api(access, api_cred_id, None, api_host, profile_id)
        .await?;
    *remote_started = true;
    let created = create_remote_repository(
        &server.git_outbound_policy,
        CreateRepoParams {
            kind: request.kind,
            api_base: &api_base,
            token: api_token.as_str(),
            api_username: None,
            owner: request.owner.as_deref(),
            name: request.name.as_deref().ok_or(ServerError::Invalid)?,
            description: request.description.as_deref(),
            private: request.private,
        },
    )
    .await
    .map_err(|e| forge_error(&e))?;
    Ok((
        created.clone_url,
        Some(created.api_url),
        created.web_url,
        Some(api_base),
    ))
}
