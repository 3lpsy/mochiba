use gatehouse_wire::{
    ActorId, CredentialPurpose, ForgeKind, ForgePermission, GitConnectionInput,
    GitConnectionRecord, GitConnectionSource, GitCredentialKind, ProfileId,
    canonical_git_repository, forge_host_recipients, git_credential_recipient,
    is_git_host_affinity,
};
use mochiba_accounts::User;
use mochiba_forge::Connection;
use mochiba_state::{Gatehouse, Principal, Profile, ServerError, StoredGitConnection};
use url::Url;

pub(super) async fn validate_connection_input(
    server: &Gatehouse,
    caller: &Principal,
    input: GitConnectionInput,
) -> Result<StoredGitConnection, ServerError> {
    if input.label.trim().is_empty()
        || input.label.len() > 128
        || input.label.chars().any(char::is_control)
        || input.permissions.is_empty()
    {
        return Err(ServerError::Invalid);
    }
    if input.kind == ForgeKind::Git
        && (!input
            .permissions
            .iter()
            .all(|p| *p == ForgePermission::Push)
            || input.api.is_some())
    {
        return Err(ServerError::Invalid);
    }
    if input.kind != ForgeKind::Git && input.api.is_none() {
        return Err(ServerError::Invalid);
    }
    if input.kind == ForgeKind::Azure
        && input.permissions.contains(&ForgePermission::Review)
        && input.reviewer_id.is_none()
    {
        return Err(ServerError::Invalid);
    }
    validate_opt_username(input.api_username.as_deref())?;
    validate_opt_username(input.push_username.as_deref())?;
    let repository =
        canonical_git_repository(&input.repository).map_err(|_| ServerError::Invalid)?;
    let repo_url = Url::parse(&repository).map_err(|_| ServerError::Invalid)?;
    if repo_url.scheme() != "https" {
        return Err(ServerError::Invalid);
    }
    mochiba_forge::ssrf::validate_https_url(&repo_url, &server.git_outbound_policy)
        .map_err(|error| crate::forge_error(&error))?;
    let api_url = match &input.api {
        Some(raw) => {
            let parsed = Url::parse(raw).map_err(|_| ServerError::Invalid)?;
            if parsed.query().is_some() || parsed.fragment().is_some() || parsed.path() == "/" {
                return Err(ServerError::Invalid);
            }
            mochiba_forge::ssrf::validate_https_url(&parsed, &server.git_outbound_policy)
                .map_err(|error| crate::forge_error(&error))?;
            let repo_host = repo_url.host_str().ok_or(ServerError::Invalid)?;
            let api_host = parsed.host_str().ok_or(ServerError::Invalid)?;
            if !is_git_host_affinity(api_host, repo_host) {
                return Err(ServerError::Invalid);
            }
            Some(parsed)
        }
        None => None,
    };
    let (_, target_user): (_, User) = server
        .document("users", &input.actor.to_string())
        .await
        .map_err(|_| ServerError::Forbidden)?;
    if !target_user.enabled {
        return Err(ServerError::Forbidden);
    }
    let (_, profile): (_, Profile) = server
        .document("profiles", &input.profile.to_string())
        .await?;
    if !profile.enabled
        || !caller.is_profile_allowed(input.profile)
        || !caller.is_target_allowed(&profile.execution)
        || !target_user.principal.is_profile_allowed(input.profile)
        || !target_user.principal.is_target_allowed(&profile.execution)
    {
        return Err(ServerError::Forbidden);
    }
    validate_connection_credentials(server, &input, &repository, &repo_url, api_url.as_ref())
        .await?;
    Ok(StoredGitConnection {
        id: input.id,
        label: input.label.trim().to_owned(),
        kind: input.kind,
        repository,
        api: api_url.map(|u| u.to_string()),
        actor: input.actor,
        profile: input.profile,
        permissions: input.permissions,
        api_credential_id: input.api_credential_id,
        push_credential_id: input.push_credential_id,
        push_username: input.push_username,
        api_username: input.api_username,
        reviewer_id: input.reviewer_id,
        enabled: input.enabled,
        created_at: 0,
        updated_at: 0,
    })
}

async fn validate_connection_credentials(
    server: &Gatehouse,
    input: &GitConnectionInput,
    repository: &str,
    repo_url: &Url,
    api_url: Option<&Url>,
) -> Result<(), ServerError> {
    if input.kind != ForgeKind::Git && input.api_credential_id.is_none() {
        return Err(ServerError::Invalid);
    }
    if input.permissions.contains(&ForgePermission::Push)
        && input.push_credential_id.is_none()
        && input.api_credential_id.is_none()
    {
        return Err(ServerError::Invalid);
    }
    let repo_recipient = git_credential_recipient(repository).map_err(|_| ServerError::Invalid)?;
    if let Some(cred_id) = input.api_credential_id.as_deref() {
        let api_host = api_url
            .and_then(Url::host_str)
            .ok_or(ServerError::Invalid)?;
        validate_credential_scope(
            server,
            input.actor,
            input.profile,
            cred_id,
            repository,
            &repo_recipient,
            api_host,
        )
        .await?;
    }
    let effective_push_cred = input.push_credential_id.as_deref().or_else(|| {
        input
            .permissions
            .contains(&ForgePermission::Push)
            .then_some(input.api_credential_id.as_deref())
            .flatten()
    });
    if let Some(cred_id) = effective_push_cred {
        let repo_host = repo_url.host_str().ok_or(ServerError::Invalid)?;
        validate_credential_scope(
            server,
            input.actor,
            input.profile,
            cred_id,
            repository,
            &repo_recipient,
            repo_host,
        )
        .await?;
    }
    Ok(())
}

async fn validate_credential_scope(
    server: &Gatehouse,
    target_actor: ActorId,
    profile_id: ProfileId,
    credential_id: &str,
    repository: &str,
    repo_recipient: &str,
    host: &str,
) -> Result<(), ServerError> {
    let record = server
        .vault()?
        .authorized_credential_for_actor(target_actor, credential_id)
        .await?;
    let host_recipients = forge_host_recipients(host).map_err(|_| ServerError::Invalid)?;
    let meta = &record.metadata;
    if !meta.is_active || meta.ai.is_some() || !meta.allowed_profiles.contains(&profile_id) {
        return Err(ServerError::Forbidden);
    }
    let matches = if let Some(git) = &meta.git {
        git.kind == GitCredentialKind::HttpsToken && git.repository == repository
    } else {
        meta.allowed_deliveries.iter().any(|d| {
            d.purpose == CredentialPurpose::GitHosting
                && (d.recipient == repo_recipient || host_recipients.contains(&d.recipient))
        })
    };
    if !matches {
        return Err(ServerError::Forbidden);
    }
    Ok(())
}

fn validate_opt_username(value: Option<&str>) -> Result<(), ServerError> {
    if let Some(v) = value
        && (v.is_empty() || v.len() > 256 || v.contains(':') || v.chars().any(char::is_control))
    {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

pub(super) fn static_to_record(id: String, conn: &Connection) -> GitConnectionRecord {
    GitConnectionRecord {
        id,
        label: conn.repository.clone(),
        kind: conn.kind,
        repository: conn.repository.clone(),
        api: conn.api.as_ref().map(Url::to_string),
        actor: conn.actor,
        profile: conn.profile,
        permissions: conn.permissions.clone(),
        api_credential_id: None,
        push_credential_id: None,
        push_username: conn.push_username.clone(),
        api_username: conn.api_username().map(str::to_owned),
        reviewer_id: conn.reviewer_id(),
        enabled: true,
        revision: None,
        source: GitConnectionSource::Static,
        read_only: true,
        has_api_credential: conn.is_api_secret_configured(),
        has_push_credential: conn.is_push_secret_configured(),
    }
}
