use crate::{
    GitError, Limits, Repository, acquire::private_root, model::ensure_commit, process, tree,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub repository: String,
    pub commit: String,
    pub sha256: String,
    pub bundle_bytes: u64,
    pub file_count: usize,
    pub checkout_bytes: u64,
}

/// An owned private artifact. Dropping it removes cached objects; it contains no authentication files.
pub struct Snapshot {
    temporary: tempfile::TempDir,
    manifest: Manifest,
}
impl Snapshot {
    pub(crate) fn new(temporary: tempfile::TempDir, manifest: Manifest) -> Self {
        Self {
            temporary,
            manifest,
        }
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
    pub fn bundle_path(&self) -> std::path::PathBuf {
        self.temporary.path().join("snapshot.bundle")
    }
}

/// Import only after authenticating the artifact grant and its expected manifest through the control plane.
pub async fn import_snapshot(
    private_cache_root: &Path,
    expected: &Manifest,
    source: &Path,
    limits: &Limits,
) -> Result<Snapshot, GitError> {
    limits.ensure_valid()?;
    ensure_manifest(expected, limits)?;
    let root = private_root(private_cache_root)?;
    let temporary = crate::acquire::temporary(&root, "git-import-")?;
    let bundle = temporary.path().join("snapshot.bundle");
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let input = options.open(source)?;
    if !input.metadata()?.is_file() {
        return Err(GitError::SnapshotMismatch);
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&bundle)?;
    let copied = std::io::copy(
        &mut input.take(expected.bundle_bytes.saturating_add(1)),
        &mut output,
    )?;
    output.flush()?;
    if copied != expected.bundle_bytes {
        return Err(GitError::SnapshotMismatch);
    }
    let (hash, length) = digest(&bundle, limits.max_bundle_bytes)?;
    if hash != expected.sha256 || length != expected.bundle_bytes {
        return Err(GitError::SnapshotMismatch);
    }
    tokio::time::timeout(
        limits.timeout,
        verify(temporary.path(), &bundle, expected, limits),
    )
    .await
    .map_err(|_| GitError::Limit)??;
    Ok(Snapshot::new(temporary, expected.clone()))
}
async fn verify(
    root: &Path,
    bundle: &Path,
    expected: &Manifest,
    limits: &Limits,
) -> Result<(), GitError> {
    let home = root.join("home");
    let repo = root.join("verify.git");
    fs::create_dir(&home)?;
    fs::create_dir(&repo)?;
    process::run(
        &repo,
        &home,
        None,
        limits,
        "initialize import",
        &["init", "--bare", "--object-format=sha1"],
    )
    .await?;
    let path = bundle.to_string_lossy();
    process::run(
        &repo,
        &home,
        None,
        limits,
        "verify bundle",
        &["bundle", "verify", &path],
    )
    .await?;
    process::run(
        &repo,
        &home,
        None,
        limits,
        "import bundle",
        &[
            "-c",
            "protocol.file.allow=always",
            "fetch",
            "--no-tags",
            "--",
            &path,
            "refs/heads/workspace:refs/heads/workspace",
        ],
    )
    .await?;
    let commit = process::run(
        &repo,
        &home,
        None,
        limits,
        "verify commit",
        &["rev-parse", "--verify", "refs/heads/workspace^{commit}"],
    )
    .await?;
    if std::str::from_utf8(&commit)
        .map_err(|_| GitError::SnapshotMismatch)?
        .trim()
        != expected.commit
    {
        return Err(GitError::SnapshotMismatch);
    }
    let (count, size) = tree::inspect(&repo, &home, &expected.commit, limits).await?;
    if count != expected.file_count || size != expected.checkout_bytes {
        return Err(GitError::SnapshotMismatch);
    }
    fs::remove_dir_all(repo)?;
    fs::remove_dir_all(home)?;
    Ok(())
}
fn ensure_manifest(manifest: &Manifest, limits: &Limits) -> Result<(), GitError> {
    Repository::parse(&manifest.repository)?;
    ensure_commit(&manifest.commit)?;
    if manifest.sha256.len() != 64
        || !manifest.sha256.bytes().all(|b| b.is_ascii_hexdigit())
        || manifest.bundle_bytes == 0
        || manifest.bundle_bytes > limits.max_bundle_bytes
        || manifest.file_count > limits.max_files
        || manifest.checkout_bytes > limits.max_checkout_bytes
    {
        return Err(GitError::SnapshotMismatch);
    }
    Ok(())
}
pub(crate) fn digest(path: &Path, maximum: u64) -> Result<(String, u64), GitError> {
    let file = fs::File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > maximum {
        return Err(GitError::Limit);
    }
    let mut input = file.take(maximum.saturating_add(1));
    let mut hash = Sha256::new();
    let mut total = 0u64;
    let mut buffer = vec![0; 32768];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > maximum {
            return Err(GitError::Limit);
        }
        hash.update(&buffer[..read]);
    }
    Ok((hex::encode(hash.finalize()), total))
}
