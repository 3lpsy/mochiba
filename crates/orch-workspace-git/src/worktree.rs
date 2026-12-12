use crate::{GitError, Limits, MaterializedWorkspace, Snapshot, acquire::temporary, process};
use gatehouse_wire::GitWorktree;
use std::{fs, path::Path};

/// Share an object database only within the server-assigned owner, source and profile pool.
pub async fn materialize_worktree(
    snapshot: &Snapshot,
    parent: &Path,
    name: &str,
    cache: &Path,
    tree: &GitWorktree,
    limits: &Limits,
) -> Result<MaterializedWorkspace, GitError> {
    crate::model::ensure_ref(&tree.branch)?;
    if !crate::model::is_name(name)
        || tree.pool.len() != 64
        || !tree.pool.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(GitError::Invalid("worktree identity"));
    }
    let cache = crate::ensure_private_cache(cache)?;
    let (parent, _) = crate::storage::trusted_parent(parent)?;
    let destination = parent.join(name);
    if destination.try_exists()? {
        return Err(GitError::DestinationConflict);
    }
    let manifest = snapshot.manifest();
    let bundle = snapshot.bundle_path();
    let (digest, bytes) = crate::snapshot::digest(&bundle, limits.max_bundle_bytes)?;
    if digest != manifest.sha256 || bytes != manifest.bundle_bytes {
        return Err(GitError::SnapshotMismatch);
    }
    let pool = cache.join(format!("{}-{}.git", tree.pool, manifest.commit));
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(pool.with_extension("lock"))?;
    tokio::time::timeout(limits.timeout, async {
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) => {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
                Err(std::fs::TryLockError::Error(error)) => return Err(GitError::from(error)),
            }
        }
        let temp = temporary(&cache, ".worktree-")?;
        let home = temp.path().join("home");
        fs::create_dir(&home)?;
        if !pool.try_exists()? {
            process::run(
                temp.path(),
                &home,
                None,
                limits,
                "seed thread object pool",
                &[
                    "-c",
                    "protocol.file.allow=always",
                    "clone",
                    "--bare",
                    "--no-hardlinks",
                    "--",
                    &bundle.to_string_lossy(),
                    "repo",
                ],
            )
            .await?;
            let repo = temp.path().join("repo");
            process::run(
                &repo,
                &home,
                None,
                limits,
                "record repository",
                &["remote", "set-url", "origin", &manifest.repository],
            )
            .await?;
            fs::rename(repo, &pool)?;
        }
        crate::tree::inspect(&pool, &home, &manifest.commit, limits).await?;
        process::run(
            &pool,
            &home,
            None,
            limits,
            "attach thread worktree",
            &[
                "worktree",
                "add",
                "-b",
                &tree.branch,
                "--",
                &destination.to_string_lossy(),
                &manifest.commit,
            ],
        )
        .await?;
        Ok(MaterializedWorkspace {
            path: destination,
            commit: manifest.commit.clone(),
            branch: Some(tree.branch.clone()),
        })
    })
    .await
    .map_err(|_| GitError::Limit)?
}
