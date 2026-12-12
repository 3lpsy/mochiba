use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use gatehouse_wire::WorkspaceBinding;
use orch_workspace_git::{CredentialSource, GitCredentials, GitError, GitReference, Repository};

use crate::CoreError;

pub(super) fn ensure_workspace_binding(
    policy: &crate::OrchestratorPolicy,
    paths: &crate::policy::AuthorizedPaths,
    binding: Option<&WorkspaceBinding>,
) -> Result<(), CoreError> {
    let is_managed = |path: &Path| {
        path.components()
            .any(|part| part.as_os_str() == ".gatehouse-workspaces")
    };
    if binding.is_none_or(|binding| !binding.is_managed) && is_managed(&paths.workspace)
        || paths
            .additional_directories
            .iter()
            .any(|path| is_managed(Path::new(path)))
    {
        return Err(CoreError::Unauthorized(
            "managed workspace paths require an authorized placement",
        ));
    }
    if let Some(storage_id) = binding.and_then(|binding| binding.storage_id.as_deref()) {
        let Some(root) = policy.shared_storage_roots.get(storage_id) else {
            return Err(CoreError::Unauthorized(
                "shared storage root is not configured on this orchestrator",
            ));
        };
        if !paths.workspace.starts_with(root) {
            return Err(CoreError::Unauthorized(
                "workspace path is outside configured shared storage root",
            ));
        }
    } else if !policy
        .allowed_workspace_roots
        .iter()
        .any(|root| paths.workspace.starts_with(root))
    {
        return Err(CoreError::Unauthorized(
            "shared storage roots require a shared-storage workspace placement",
        ));
    }
    Ok(())
}

/// Recursively align ownership inside `root` without following symlinks outside the checkout.
#[cfg(target_os = "linux")]
pub(crate) fn chown_tree_no_follow(root: &Path, uid: nix::unistd::Uid, gid: nix::unistd::Gid) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            continue;
        };
        let _ = nix::unistd::fchownat(
            nix::fcntl::AT_FDCWD,
            &current,
            Some(uid),
            Some(gid),
            nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
        );
        if meta.is_dir()
            && let Ok(entries) = std::fs::read_dir(&current)
        {
            for entry in entries.flatten() {
                stack.push(entry.path());
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub(super) fn git_reference(value: &str) -> Result<GitReference, GitError> {
    let reference = if value == "HEAD" {
        GitReference::DefaultBranch
    } else if value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit()) {
        GitReference::Commit(value.to_ascii_lowercase())
    } else if let Some(tag) = value.strip_prefix("refs/tags/") {
        GitReference::Tag(tag.into())
    } else {
        GitReference::Branch(value.strip_prefix("refs/heads/").unwrap_or(value).into())
    };
    reference.ensure_valid()?;
    Ok(reference)
}

#[cfg(target_os = "linux")]
pub(super) struct BoundCredentials<'a> {
    pub binding: &'a WorkspaceBinding,
    pub source: Option<&'a dyn orch_workspace_git::WorkspaceCredentialSource>,
}

#[cfg(target_os = "linux")]
#[async_trait::async_trait]
impl CredentialSource for BoundCredentials<'_> {
    async fn resolve(&self, repository: &Repository) -> Result<GitCredentials, GitError> {
        let Some(grant) = self
            .binding
            .git
            .as_ref()
            .and_then(|git| git.credential.as_ref())
        else {
            return Ok(GitCredentials::Anonymous);
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| GitError::CredentialDenied)?
            .as_secs();
        if grant.expires_at_unix_seconds <= now
            || grant.expires_at_unix_seconds > now.saturating_add(300)
        {
            return Err(GitError::CredentialDenied);
        }
        self.source
            .ok_or(GitError::CredentialDenied)?
            .resolve(self.binding, repository)
            .await
    }
}
