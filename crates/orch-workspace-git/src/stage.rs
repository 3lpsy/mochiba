use std::fs;
use std::path::{Path, PathBuf};

use crate::{GitError, Limits, MaterializedWorkspace, Snapshot, materialize, snapshot};

/// Verified standalone Git bundle staged for an isolated runtime (e.g. Kubernetes init container).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedBundle {
    pub path: PathBuf,
    pub sha256: String,
    pub commit: String,
    pub canonical_url: String,
    pub bundle_bytes: u64,
}

/// Stage a verified standalone checkout directory (never a host worktree `.git` pointer).
pub async fn stage_snapshot(
    snapshot: &Snapshot,
    authorized_parent: &Path,
    directory_name: &str,
    branch: Option<&str>,
    limits: &Limits,
) -> Result<MaterializedWorkspace, GitError> {
    let materialized =
        materialize(snapshot, authorized_parent, directory_name, branch, limits).await?;
    // Ensure `.git` is a standalone directory, never a host worktree gitdir pointer.
    let git_dir = materialized.path.join(".git");
    let metadata = fs::symlink_metadata(&git_dir)?;
    if !metadata.is_dir() {
        return Err(GitError::SnapshotMismatch);
    }
    Ok(materialized)
}

/// Stage a verified Git bundle file bounded by `max_bytes` for inline runtime transfer.
pub fn stage_bundle(
    snapshot: &Snapshot,
    staging_dir: &Path,
    file_name: &str,
    max_bytes: u64,
    limits: &Limits,
) -> Result<StagedBundle, GitError> {
    limits.ensure_valid()?;
    if max_bytes == 0 || !crate::model::is_name(file_name) {
        return Err(GitError::Invalid("staged bundle parameters"));
    }
    let bundle_src = snapshot.bundle_path();
    let manifest = snapshot.manifest();
    let effective_limit = max_bytes.min(limits.max_bundle_bytes);
    let (hash, length) = snapshot::digest(&bundle_src, effective_limit)?;
    if hash != manifest.sha256 || length != manifest.bundle_bytes || length > max_bytes {
        return Err(GitError::SnapshotMismatch);
    }
    fs::create_dir_all(staging_dir)?;
    let dest = staging_dir.join(file_name);
    fs::copy(&bundle_src, &dest)?;
    Ok(StagedBundle {
        path: dest,
        sha256: manifest.sha256.clone(),
        commit: manifest.commit.clone(),
        canonical_url: manifest.repository.clone(),
        bundle_bytes: length,
    })
}

/// Create and digest-verify a bounded Git bundle from an existing standalone placement checkout.
pub async fn stage_bundle_from_checkout(
    checkout_dir: &Path,
    canonical_url: &str,
    staging_dir: &Path,
    file_name: &str,
    max_bytes: u64,
    limits: &Limits,
) -> Result<StagedBundle, GitError> {
    limits.ensure_valid()?;
    if max_bytes == 0 || !crate::model::is_name(file_name) {
        return Err(GitError::Invalid("staged bundle parameters"));
    }
    let repo = crate::Repository::parse(canonical_url)?;
    let git_dir = checkout_dir.join(".git");
    if !fs::symlink_metadata(&git_dir)?.is_dir() {
        return Err(GitError::SnapshotMismatch);
    }
    fs::create_dir_all(staging_dir)?;
    let head_bytes = crate::process::run(
        checkout_dir,
        staging_dir,
        None,
        limits,
        "rev-parse",
        &["rev-parse", "--verify", "HEAD"],
    )
    .await?;
    let commit = String::from_utf8(head_bytes)
        .map_err(|_| GitError::SnapshotMismatch)?
        .trim()
        .to_ascii_lowercase();
    if commit.len() != 40 || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(GitError::SnapshotMismatch);
    }
    let partial = staging_dir.join(format!("{file_name}.partial"));
    let partial_str = partial.to_str().ok_or(GitError::Invalid("bundle path"))?;
    let bundle_res = crate::process::run(
        checkout_dir,
        staging_dir,
        None,
        limits,
        "bundle",
        &["bundle", "create", partial_str, "HEAD"],
    )
    .await;
    if let Err(error) = bundle_res {
        let _ = fs::remove_file(&partial);
        return Err(error);
    }
    let effective_limit = max_bytes.min(limits.max_bundle_bytes);
    let (sha256, length) = match snapshot::digest(&partial, effective_limit) {
        Ok(pair) if pair.1 <= max_bytes => pair,
        Ok(_) => {
            let _ = fs::remove_file(&partial);
            return Err(GitError::Limit);
        }
        Err(error) => {
            let _ = fs::remove_file(&partial);
            return Err(error);
        }
    };
    let dest = staging_dir.join(file_name);
    fs::rename(&partial, &dest)?;
    Ok(StagedBundle {
        path: dest,
        sha256,
        commit,
        canonical_url: repo.as_str().to_owned(),
        bundle_bytes: length,
    })
}
