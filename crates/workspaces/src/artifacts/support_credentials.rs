use gatehouse_wire::{CredentialPurpose, ProfileId};
use gatehouse_workspace::{Workspace, WorkspaceSource};
use mochiba_state::{Gatehouse, Principal, ServerError};

pub(super) async fn workspace_git_credential_profiles(
    server: &Gatehouse,
    actor: &Principal,
    workspace: &Workspace,
    is_ready: bool,
) -> Result<Option<Vec<ProfileId>>, ServerError> {
    let WorkspaceSource::Git {
        repository,
        credential_id: Some(id),
        acquisition,
        ..
    } = &workspace.source
    else {
        return Ok(None);
    };
    if is_ready {
        return Ok(None);
    }
    let Some(vault) = server.vault.as_ref() else {
        return Ok(Some(Vec::new()));
    };
    let record = match vault
        .get_usable(
            gatehouse_vault::Access {
                actor_id: actor.actor_id,
                is_admin: actor.is_admin,
            },
            id,
        )
        .await
    {
        Ok(record) => record,
        Err(gatehouse_vault::VaultError::Denied | gatehouse_vault::VaultError::Missing) => {
            return Ok(Some(Vec::new()));
        }
        Err(error) => return Err(error.into()),
    };
    let metadata = record.metadata;
    let recipient =
        gatehouse_wire::git_credential_recipient(repository).map_err(|_| ServerError::Invalid)?;
    let host_recipients = url::Url::parse(repository)
        .ok()
        .filter(|u| u.scheme() == "https")
        .and_then(|u| u.host_str().map(str::to_owned))
        .and_then(|h| gatehouse_wire::forge_host_recipients(&h).ok())
        .unwrap_or_default();
    let is_legacy = metadata
        .git
        .as_ref()
        .is_some_and(|git| git.repository == *repository)
        && metadata.allowed_deliveries.iter().any(|delivery| {
            delivery.purpose == CredentialPurpose::AssetFetch && delivery.recipient == recipient
        });
    let is_git_hosting = *acquisition == gatehouse_workspace::AcquisitionRoute::Gatehouse
        && repository.starts_with("https://")
        && metadata.git.is_none()
        && metadata.ai.is_none()
        && metadata.allowed_deliveries.iter().any(|delivery| {
            delivery.purpose == CredentialPurpose::GitHosting
                && (delivery.recipient == recipient
                    || host_recipients.contains(&delivery.recipient))
        });
    if metadata.ensure_valid().is_err() || !(is_legacy || is_git_hosting) {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(
        metadata
            .allowed_profiles
            .into_iter()
            .filter(|id| workspace.allowed_profiles.contains(id))
            .collect(),
    ))
}
