use crate::connections::list_dynamic_connections;
use gatehouse_wire::{ForgeKind, ForgePermission, SessionAction, SessionId};
use gatehouse_workspace::WorkspaceSource;
use mochiba_conversations::ConversationCheckpointsRecords as _;
use mochiba_forge::{Connection, DynamicConnectionSpec, Registry};
use mochiba_state::{Gatehouse, Principal, ServerError, SessionPublishedRepo};
use mochiba_workspaces::{WorkspaceBindings as _, WorkspaceService as _};
use std::future::Future;
use url::Url;

pub trait GitAccess: Sized {
    fn with_forges_env(self) -> Result<Self, ServerError>;
    fn forge_connection(
        &self,
        actor: &Principal,
        id: SessionId,
        write: bool,
    ) -> impl Future<Output = Result<Option<Connection>, ServerError>> + Send;
}

impl GitAccess for Gatehouse {
    fn with_forges_env(mut self) -> Result<Self, ServerError> {
        if let Some(path) = std::env::var_os("MOCHIBA_GIT_CONNECTIONS") {
            self.forges = std::sync::Arc::new(
                Registry::load(std::path::Path::new(&path)).map_err(|error| forge_error(&error))?,
            );
        }
        Ok(self)
    }

    async fn forge_connection(
        &self,
        actor: &Principal,
        id: SessionId,
        write: bool,
    ) -> Result<Option<Connection>, ServerError> {
        let record = self
            .checkpoint_access(actor, id, SessionAction::BrowseFiles)
            .await?;
        self.ensure_session_workspace_access(actor, &record).await?;
        if write {
            self.checkpoint_access(actor, id, SessionAction::Terminal)
                .await?;
            self.checkpoint_access(actor, id, SessionAction::WriteFiles)
                .await?;
        }
        let target = resolve_session_repo(self, actor, id, record.start.request.profile_id).await?;
        let Some((profile_id, repository)) = target else {
            return Ok(None);
        };
        if let Some(conn) =
            resolve_dynamic_connection(self, actor, profile_id, &repository, write).await?
        {
            return Ok(Some(conn));
        }
        Ok(self
            .forges
            .connection(actor.actor_id, profile_id, &repository)
            .cloned()
            .map(|conn| conn.with_outbound_policy(self.git_outbound_policy.clone())))
    }
}

async fn resolve_session_repo(
    server: &Gatehouse,
    actor: &Principal,
    id: SessionId,
    session_profile: gatehouse_wire::ProfileId,
) -> Result<Option<(gatehouse_wire::ProfileId, String)>, ServerError> {
    if let Some(binding) = server.workspace_session_binding(id).await?
        && let Some(git) = binding.git
    {
        let workspace = server.workspace(actor, &binding.workspace_id).await?;
        if !matches!(&workspace.value.source, WorkspaceSource::Git { repository, .. } if repository == &git.repository)
        {
            return Err(ServerError::Forbidden);
        }
        return Ok(Some((binding.profile_id, git.repository)));
    }
    if let Some(doc) = server
        .store
        .get("session_published_repos", &id.to_string())
        .await?
    {
        let link: SessionPublishedRepo =
            serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
        if link.actor_id == actor.actor_id && link.profile_id == session_profile {
            return Ok(Some((link.profile_id, link.repository)));
        }
    }
    Ok(None)
}

async fn resolve_dynamic_connection(
    server: &Gatehouse,
    actor: &Principal,
    profile_id: gatehouse_wire::ProfileId,
    repository: &str,
    write: bool,
) -> Result<Option<Connection>, ServerError> {
    let dynamic = list_dynamic_connections(server).await?;
    let Some((_, stored)) = dynamic.into_iter().find(|(_, row)| {
        row.enabled
            && row.actor == actor.actor_id
            && row.profile == profile_id
            && row.repository == repository
    }) else {
        return Ok(None);
    };
    let vault = server.vault()?;
    let access = gatehouse_vault::Access {
        actor_id: actor.actor_id,
        is_admin: actor.is_admin,
    };
    let api_url = stored
        .api
        .as_deref()
        .map(|raw| Url::parse(raw).map_err(|_| ServerError::Invalid))
        .transpose()?;
    let api_token = if stored.kind == ForgeKind::Git {
        None
    } else {
        let cred_id = stored
            .api_credential_id
            .as_deref()
            .ok_or(ServerError::Forbidden)?;
        let api_host = api_url
            .as_ref()
            .and_then(Url::host_str)
            .ok_or(ServerError::Invalid)?;
        Some(
            vault
                .resolve_forge_api(
                    access,
                    cred_id,
                    Some(&stored.repository),
                    api_host,
                    profile_id,
                )
                .await?,
        )
    };
    let (push_username, push_token) =
        if write && stored.permissions.contains(&ForgePermission::Push) {
            let cred_id = stored
                .push_credential_id
                .as_deref()
                .or(stored.api_credential_id.as_deref())
                .ok_or(ServerError::Forbidden)?;
            let (user, token) = vault
                .resolve_forge_push(
                    access,
                    cred_id,
                    &stored.repository,
                    profile_id,
                    stored.push_username.as_deref(),
                )
                .await?;
            (Some(user.as_str().to_owned()), Some(token))
        } else {
            (stored.push_username.clone(), None)
        };
    Ok(Some(Connection::from_dynamic(DynamicConnectionSpec {
        kind: stored.kind,
        repository: stored.repository,
        api: api_url,
        actor: stored.actor,
        profile: stored.profile,
        permissions: stored.permissions,
        api_token,
        push_token,
        push_username,
        api_username: stored.api_username,
        reviewer_id: stored.reviewer_id,
        outbound_policy: server.git_outbound_policy.clone(),
    })))
}

pub fn forge_error(value: &mochiba_forge::Error) -> ServerError {
    match value {
        mochiba_forge::Error::Configuration => ServerError::Invalid,
        mochiba_forge::Error::NotFound => ServerError::NotFound,
        mochiba_forge::Error::Denied => ServerError::Forbidden,
        mochiba_forge::Error::Conflict => ServerError::Conflict,
        mochiba_forge::Error::Unavailable | mochiba_forge::Error::Response => {
            ServerError::Unavailable
        }
    }
}
