use gatehouse_wire::{ActorId, ProfileId};
use mochiba_state::{Gatehouse, ServerError, StoredGitConnection};

/// Looks up an enabled dynamic Git connection matching `(actor, profile, exact repository)`.
pub(super) async fn find_dynamic_git_connection(
    server: &Gatehouse,
    actor: ActorId,
    profile: ProfileId,
    repository: &str,
) -> Result<Option<StoredGitConnection>, ServerError> {
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("git_connections", after.as_deref(), 100)
            .await?;
        for doc in page.documents {
            let stored: StoredGitConnection =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if stored.enabled
                && stored.actor == actor
                && stored.profile == profile
                && stored.repository == repository
            {
                return Ok(Some(stored));
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(None);
        }
    }
}

/// Checks whether any enabled dynamic Git connection for `actor` matches `repository` across `profiles`.
pub(super) async fn is_dynamic_git_origin_allowed(
    server: &Gatehouse,
    actor: ActorId,
    profiles: &std::collections::BTreeSet<ProfileId>,
    repository: &str,
) -> Result<bool, ServerError> {
    if !repository.starts_with("https://") {
        return Ok(false);
    }
    let mut after = None;
    loop {
        let page = server
            .store
            .list_page("git_connections", after.as_deref(), 100)
            .await?;
        for doc in page.documents {
            let stored: StoredGitConnection =
                serde_json::from_value(doc.value).map_err(|_| ServerError::Unavailable)?;
            if stored.enabled
                && stored.actor == actor
                && profiles.contains(&stored.profile)
                && stored.repository == repository
            {
                return Ok(true);
            }
        }
        after = page.next;
        if after.is_none() {
            return Ok(false);
        }
    }
}

/// Checks whether a static `MOCHIBA_GIT_CONNECTIONS` entry authorizes HTTPS acquisition for `actor`.
pub(super) fn is_static_forge_origin_allowed(
    server: &Gatehouse,
    actor: ActorId,
    profiles: &std::collections::BTreeSet<ProfileId>,
    repository: &str,
) -> bool {
    repository.starts_with("https://")
        && profiles.iter().any(|profile| {
            server
                .forges
                .connection(actor, *profile, repository)
                .is_some()
        })
}
