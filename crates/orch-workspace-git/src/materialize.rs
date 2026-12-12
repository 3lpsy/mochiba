use crate::{
    GitError, Limits, Snapshot,
    model::{ensure_ref, is_name},
    process, snapshot, tree,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Debug)]
pub struct MaterializedWorkspace {
    pub path: PathBuf,
    pub commit: String,
    pub branch: Option<String>,
}

/// The caller authorizes placement and owns cleanup; existing paths are never reset or overwritten.
pub async fn materialize(
    snapshot: &Snapshot,
    authorized_parent: &Path,
    directory_name: &str,
    branch: Option<&str>,
    limits: &Limits,
) -> Result<MaterializedWorkspace, GitError> {
    limits.ensure_valid()?;
    if !is_name(directory_name) {
        return Err(GitError::Invalid("placement directory name"));
    }
    if let Some(branch) = branch {
        ensure_ref(branch)?;
    }
    let (parent, directory) = crate::storage::trusted_parent(authorized_parent)?;
    if parent.join(directory_name).try_exists()? {
        return Err(GitError::DestinationConflict);
    }
    tokio::time::timeout(
        limits.timeout,
        place(
            snapshot,
            &parent,
            &directory,
            directory_name,
            branch,
            limits,
        ),
    )
    .await
    .map_err(|_| GitError::Limit)?
}
async fn place(
    snapshot: &Snapshot,
    parent: &Path,
    parent_directory: &fs::File,
    name: &str,
    branch: Option<&str>,
    limits: &Limits,
) -> Result<MaterializedWorkspace, GitError> {
    let bundle = snapshot.bundle_path();
    let manifest = snapshot.manifest();
    let (hash, length) = snapshot::digest(&bundle, limits.max_bundle_bytes)?;
    if hash != manifest.sha256 || length != manifest.bundle_bytes {
        return Err(GitError::SnapshotMismatch);
    }
    let temporary = crate::acquire::temporary(parent, ".git-placement-")?;
    let home = temporary.path().join("home");
    fs::create_dir(&home)?;
    let repository = temporary.path().join("tree");
    let bundle_path = bundle.to_string_lossy();
    process::run(
        temporary.path(),
        &home,
        None,
        limits,
        "clone bundle",
        &[
            "-c",
            "protocol.file.allow=always",
            "clone",
            "--no-checkout",
            "--no-hardlinks",
            "--",
            &bundle_path,
            "tree",
        ],
    )
    .await?;
    tree::inspect(&repository, &home, &manifest.commit, limits).await?;
    let mut checkout = vec![
        "checkout",
        "--force",
        "--detach",
        manifest.commit.as_str(),
        "--",
    ];
    if let Some(branch) = branch {
        checkout = vec![
            "checkout",
            "--force",
            "-B",
            branch,
            manifest.commit.as_str(),
            "--",
        ];
    }
    process::run(&repository, &home, None, limits, "checkout", &checkout).await?;
    process::run(
        &repository,
        &home,
        None,
        limits,
        "set repository origin",
        &["remote", "set-url", "origin", &manifest.repository],
    )
    .await?;
    tree::ensure_disk(temporary.path(), limits)?;
    publish(parent, parent_directory, &repository, name)?;
    Ok(MaterializedWorkspace {
        path: parent.join(name),
        commit: manifest.commit.clone(),
        branch: branch.map(str::to_owned),
    })
}
#[cfg(target_os = "linux")]
fn publish(parent: &Path, directory: &fs::File, source: &Path, name: &str) -> Result<(), GitError> {
    let relative = source
        .strip_prefix(parent)
        .map_err(|_| GitError::DestinationConflict)?;
    nix::fcntl::renameat2(
        directory,
        relative,
        directory,
        name,
        nix::fcntl::RenameFlags::RENAME_NOREPLACE,
    )
    .map_err(|_| GitError::DestinationConflict)
}
#[cfg(not(target_os = "linux"))]
fn publish(
    _parent: &Path,
    _directory: &fs::File,
    _source: &Path,
    _name: &str,
) -> Result<(), GitError> {
    Err(GitError::DestinationConflict)
}
