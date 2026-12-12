use super::dynamic_origin::find_dynamic_git_connection;
use crate::git::workspace_git_commit;
use gatehouse_wire::ProfileId;
use mochiba_state::{Gatehouse, Principal, ServerError};
use orch_workspace_git::{
    AcquisitionRequest, GitReference, PinnedOrigin, Repository, TrustedOrigin,
};

#[allow(clippy::too_many_arguments)]
pub(super) async fn build_acquisition_request(
    server: &Gatehouse,
    cache: &mochiba_state::workspace_artifacts::Artifacts,
    actor: &Principal,
    profile_id: ProfileId,
    id: &str,
    repository: &str,
    reference: &str,
    ssh_known_hosts: Option<&str>,
    ca_pem: Option<&str>,
) -> Result<(AcquisitionRequest, Option<PinnedOrigin>, Option<String>), ServerError> {
    let parsed_repository = Repository::parse(repository).map_err(|_| ServerError::Invalid)?;
    let origin = parsed_repository.origin();
    let dynamic_conn =
        find_dynamic_git_connection(server, actor.actor_id, profile_id, repository).await?;
    let static_conn = server
        .forges
        .connection(actor.actor_id, profile_id, repository);
    let push_username = dynamic_conn
        .as_ref()
        .and_then(|c| c.push_username.clone())
        .or_else(|| static_conn.and_then(|c| c.push_username.clone()));
    let extra_origin = if cache.origins.contains(&origin) {
        if origin.starts_with("ssh://")
            && ssh_known_hosts.is_none()
            && !cache.ssh_known_hosts_origins.contains(&origin)
        {
            return Err(ServerError::Unavailable);
        }
        None
    } else if origin.starts_with("https://") && (dynamic_conn.is_some() || static_conn.is_some()) {
        let parsed_url = url::Url::parse(repository).map_err(|_| ServerError::Invalid)?;
        let pinned_addrs = mochiba_forge::ssrf::resolve_and_validate_addrs(
            &parsed_url,
            &server.git_outbound_policy,
        )
        .await
        .map_err(|_| ServerError::Forbidden)?;
        Some(PinnedOrigin {
            trust: TrustedOrigin {
                origin,
                ca_pem: server.git_outbound_policy.extra_ca_pem.clone(),
                ssh_known_hosts: None,
            },
            pinned_addrs: Some(pinned_addrs),
        })
    } else {
        return Err(ServerError::Unavailable);
    };
    let request = AcquisitionRequest {
        repository: parsed_repository,
        reference: match workspace_git_commit(server, id).await? {
            Some(commit) => GitReference::Commit(commit),
            None => reference_for(reference)?,
        },
        ca_pem: ca_pem.map(|pem| pem.as_bytes().to_vec()),
        ssh_known_hosts: ssh_known_hosts.map(str::to_owned),
    };
    Ok((request, extra_origin, push_username))
}

fn reference_for(reference: &str) -> Result<GitReference, ServerError> {
    let value = if reference == "HEAD" {
        GitReference::DefaultBranch
    } else if reference.len() == 40 && reference.bytes().all(|b| b.is_ascii_hexdigit()) {
        GitReference::Commit(reference.into())
    } else if let Some(tag) = reference.strip_prefix("refs/tags/") {
        GitReference::Tag(tag.into())
    } else {
        GitReference::Branch(
            reference
                .strip_prefix("refs/heads/")
                .unwrap_or(reference)
                .into(),
        )
    };
    value.ensure_valid().map_err(|_| ServerError::Invalid)?;
    Ok(value)
}
