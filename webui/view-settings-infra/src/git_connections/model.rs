use std::collections::BTreeSet;

use gatehouse_webui_api::{CredentialRecord, Machine};
use gatehouse_wire::{
    CredentialPurpose, ForgeKind, ForgePermission, GitConnectionInput, GitCredentialKind, ProfileId,
};
use gatehouse_workspace::PlacementPolicy;

pub(super) const ALL_KINDS: [(ForgeKind, &str); 6] = [
    (ForgeKind::Github, "GitHub"),
    (ForgeKind::Forgejo, "Forgejo / Gitea"),
    (ForgeKind::Gitlab, "GitLab"),
    (ForgeKind::Bitbucket, "Bitbucket"),
    (ForgeKind::Azure, "Azure DevOps"),
    (ForgeKind::Git, "Generic HTTPS Git"),
];

pub(super) const ALL_PERMISSIONS: [(ForgePermission, &str); 5] = [
    (ForgePermission::Read, "Read"),
    (ForgePermission::Open, "Open PR"),
    (ForgePermission::Review, "Review"),
    (ForgePermission::Merge, "Merge"),
    (ForgePermission::Push, "Push"),
];

pub(super) fn kind_label(kind: ForgeKind) -> &'static str {
    ALL_KINDS
        .iter()
        .find(|(k, _)| *k == kind)
        .map_or("Git", |(_, label)| *label)
}

pub(super) fn kind_id(kind: ForgeKind) -> &'static str {
    match kind {
        ForgeKind::Github => "github",
        ForgeKind::Gitlab => "gitlab",
        ForgeKind::Bitbucket => "bitbucket",
        ForgeKind::Azure => "azure",
        ForgeKind::Forgejo => "forgejo",
        ForgeKind::Git => "git",
    }
}

pub(super) fn parse_kind(value: &str) -> ForgeKind {
    match value {
        "gitlab" => ForgeKind::Gitlab,
        "bitbucket" => ForgeKind::Bitbucket,
        "azure" => ForgeKind::Azure,
        "forgejo" => ForgeKind::Forgejo,
        "git" => ForgeKind::Git,
        _ => ForgeKind::Github,
    }
}

pub(super) fn permission_label(permission: ForgePermission) -> &'static str {
    ALL_PERMISSIONS
        .iter()
        .find(|(p, _)| *p == permission)
        .map_or("Read", |(_, label)| *label)
}

pub(super) fn format_permissions(permissions: &BTreeSet<ForgePermission>) -> String {
    permissions
        .iter()
        .map(|p| permission_label(*p))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Suggests a forge API endpoint URL from a canonical HTTPS repository URL.
pub(super) fn suggest_api_url(kind: ForgeKind, repository: &str) -> Option<String> {
    let rest = repository
        .trim()
        .strip_prefix("https://")
        .or_else(|| repository.trim().strip_prefix("HTTPS://"))?;
    let (host, raw_path) = rest.split_once('/')?;
    if host.is_empty() || host.contains('@') {
        return None;
    }
    let host_lower = host.to_ascii_lowercase();
    let trimmed = raw_path
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_matches('/');
    let repo_path = trimmed.strip_suffix(".git").unwrap_or(trimmed);
    let segments: Vec<&str> = repo_path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }
    match kind {
        ForgeKind::Github => {
            let owner = segments[0];
            let repo = segments[1];
            if host_lower == "github.com" {
                Some(format!("https://api.github.com/repos/{owner}/{repo}"))
            } else {
                Some(format!("https://{host_lower}/api/v3/repos/{owner}/{repo}"))
            }
        }
        ForgeKind::Forgejo => {
            let owner = segments[0];
            let repo = segments[1];
            Some(format!("https://{host_lower}/api/v1/repos/{owner}/{repo}"))
        }
        ForgeKind::Gitlab => {
            let encoded = segments.join("%2F");
            Some(format!("https://{host_lower}/api/v4/projects/{encoded}"))
        }
        ForgeKind::Bitbucket => {
            let owner = segments[0];
            let repo = segments[1];
            Some(format!(
                "https://api.bitbucket.org/2.0/repositories/{owner}/{repo}"
            ))
        }
        ForgeKind::Azure | ForgeKind::Git => None,
    }
}

/// Returns true when a Vault credential can be selected for a Git hosting connection.
pub(super) fn is_git_credential(record: &CredentialRecord) -> bool {
    let meta = &record.metadata;
    if !meta.is_active || meta.ai.is_some() {
        return false;
    }
    if let Some(git) = &meta.git {
        return git.kind == GitCredentialKind::HttpsToken;
    }
    meta.allowed_deliveries
        .iter()
        .any(|d| d.purpose == CredentialPurpose::GitHosting)
}

pub(super) fn ensure_draft(input: &GitConnectionInput) -> Result<(), String> {
    if input.id.trim().is_empty()
        || input.id.len() > 128
        || !input
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
    {
        return Err(
            "Connection ID must use 1 to 128 letters, digits, hyphens, or underscores.".into(),
        );
    }
    if input.label.trim().is_empty() || input.label.len() > 128 {
        return Err("Enter a connection label (up to 128 characters).".into());
    }
    if !input.repository.trim().starts_with("https://") {
        return Err("Repository URL must start with https://.".into());
    }
    if input.permissions.is_empty() {
        return Err("Select at least one permission.".into());
    }
    if input.kind == ForgeKind::Git {
        if !input
            .permissions
            .iter()
            .all(|p| *p == ForgePermission::Push)
        {
            return Err("Generic HTTPS Git connections support Push permission only.".into());
        }
        if input.api.is_some() {
            return Err("Generic HTTPS Git connections do not use an API URL.".into());
        }
        if input.push_credential_id.is_none() {
            return Err("Choose a Vault push credential for generic HTTPS Git.".into());
        }
    } else {
        if input
            .api
            .as_deref()
            .is_none_or(|api| !api.trim().starts_with("https://"))
        {
            return Err("Enter an HTTPS API URL for this forge.".into());
        }
        if input.api_credential_id.is_none() {
            return Err("Choose a Vault API credential.".into());
        }
    }
    if input.kind == ForgeKind::Azure
        && input.permissions.contains(&ForgePermission::Review)
        && input.reviewer_id.is_none()
    {
        return Err("Azure DevOps Review permission requires a Reviewer UUID.".into());
    }
    Ok(())
}

pub(super) fn eligible_machines(machines: &[Machine], profile: ProfileId) -> Vec<&Machine> {
    machines
        .iter()
        .filter(|m| m.profile_id == profile && !m.is_revoked && !m.is_draining)
        .collect()
}

pub(super) fn placement_for_choice(
    choice: &str,
    machines: &[Machine],
    profile: ProfileId,
) -> Result<PlacementPolicy, String> {
    if choice == "any" {
        let ids: BTreeSet<String> = eligible_machines(machines, profile)
            .into_iter()
            .map(|m| m.id.clone())
            .collect();
        if ids.is_empty() {
            return Err("No active orchestrator is available for this profile.".into());
        }
        return Ok(PlacementPolicy::Eligible { machine_ids: ids });
    }
    if let Some(storage_id) = choice.strip_prefix("storage:") {
        return Ok(PlacementPolicy::SharedStorage {
            storage_id: storage_id.to_owned(),
        });
    }
    if let Some(machine_id) = choice.strip_prefix("machine:") {
        return Ok(PlacementPolicy::Orchestrator {
            machine_id: machine_id.to_owned(),
        });
    }
    Err("Choose a valid placement target.".into())
}
