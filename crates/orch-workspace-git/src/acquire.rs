pub use crate::acquire_helpers::private_root;
pub(crate) use crate::acquire_helpers::temporary;
use crate::acquire_helpers::{fetch_arguments, normalize_trusted_origin};
use crate::{
    AcquisitionPolicy, AcquisitionRequest, CredentialSource, GitError, Snapshot, auth,
    model::ensure_commit, pinned_proxy::PinnedHttpsProxy, process, snapshot, tree,
};
use std::{
    fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

pub struct PinnedOrigin {
    pub trust: crate::TrustedOrigin,
    pub pinned_addrs: Option<Vec<SocketAddr>>,
}

pub struct GitAcquirer {
    root: PathBuf,
    policy: AcquisitionPolicy,
}
impl GitAcquirer {
    pub fn new(
        private_cache_root: impl AsRef<Path>,
        mut policy: AcquisitionPolicy,
    ) -> Result<Self, GitError> {
        policy.limits.ensure_valid()?;
        let root = private_root(private_cache_root.as_ref())?;
        if policy.trusted_origins.len() > 256 {
            return Err(GitError::Invalid("trusted Git origins"));
        }
        for entry in &mut policy.trusted_origins {
            normalize_trusted_origin(entry)?;
        }
        Ok(Self { root, policy })
    }
    pub async fn acquire(
        &self,
        request: &AcquisitionRequest,
        credentials: &dyn CredentialSource,
    ) -> Result<Snapshot, GitError> {
        self.acquire_with_origin(request, credentials, None).await
    }
    pub async fn acquire_with_origin(
        &self,
        request: &AcquisitionRequest,
        credentials: &dyn CredentialSource,
        extra_origin: Option<PinnedOrigin>,
    ) -> Result<Snapshot, GitError> {
        let extra = match extra_origin {
            Some(mut entry) => {
                normalize_trusted_origin(&mut entry.trust)?;
                Some(entry)
            }
            None => None,
        };
        tokio::time::timeout(
            self.policy.limits.timeout,
            self.acquire_inner(request, credentials, None, extra.as_ref()),
        )
        .await
        .map_err(|_| GitError::Limit)?
    }
    async fn acquire_inner(
        &self,
        request: &AcquisitionRequest,
        credentials: &dyn CredentialSource,
        fixture: Option<&Path>,
        extra_origin: Option<&PinnedOrigin>,
    ) -> Result<Snapshot, GitError> {
        let repo_origin = request.repository.origin();
        let trust = self
            .policy
            .trusted_origins
            .iter()
            .find(|entry| entry.origin == repo_origin)
            .or_else(|| {
                extra_origin
                    .map(|entry| &entry.trust)
                    .filter(|entry| entry.origin == repo_origin)
            })
            .ok_or(GitError::OriginDenied)?;
        let refspec = request.reference.refspec()?;
        let material = credentials.resolve(&request.repository).await?;
        let temporary = temporary(&self.root, "git-acquire-")?;
        let home = temporary.path().join("home");
        fs::create_dir(&home)?;
        let effective_trust = crate::TrustedOrigin {
            origin: trust.origin.clone(),
            ca_pem: trust.ca_pem.clone().or_else(|| request.ca_pem.clone()),
            ssh_known_hosts: trust
                .ssh_known_hosts
                .clone()
                .or_else(|| request.ssh_known_hosts.clone()),
        };
        let proxy = match extra_origin.and_then(|entry| entry.pinned_addrs.as_ref()) {
            Some(addrs) if fixture.is_none() => {
                Some(PinnedHttpsProxy::start(&request.repository, addrs.clone()).await?)
            }
            _ => None,
        };
        let proxy_url = proxy.as_ref().map(PinnedHttpsProxy::proxy_url);
        let auth = auth::prepare(
            &home,
            &request.repository,
            &effective_trust,
            material,
            proxy_url.as_deref(),
        )?;
        let repo = temporary.path().join("repository.git");
        fs::create_dir(&repo)?;
        let limits = &self.policy.limits;
        process::run(
            &repo,
            &home,
            None,
            limits,
            "initialize",
            &["init", "--bare", "--object-format=sha1"],
        )
        .await?;
        let local = fixture.map(|path| path.to_string_lossy().into_owned());
        let arguments = fetch_arguments(request.repository.as_str(), &refspec, local.as_deref())?;
        process::run(&repo, &home, Some(&auth), limits, "fetch", &arguments).await?;
        drop(proxy);
        finalize_snapshot(temporary, &repo, &home, request, limits).await
    }
    #[cfg(test)]
    pub(crate) async fn acquire_fixture(
        &self,
        request: &AcquisitionRequest,
        credentials: &dyn CredentialSource,
        path: &Path,
    ) -> Result<Snapshot, GitError> {
        self.acquire_inner(request, credentials, Some(path), None)
            .await
    }
}

async fn finalize_snapshot(
    temporary: tempfile::TempDir,
    repo: &Path,
    home: &Path,
    request: &AcquisitionRequest,
    limits: &crate::Limits,
) -> Result<Snapshot, GitError> {
    let commit = process::run(
        repo,
        home,
        None,
        limits,
        "resolve commit",
        &["rev-parse", "--verify", "refs/gatehouse/source^{commit}"],
    )
    .await?;
    let commit = std::str::from_utf8(&commit)
        .map_err(|_| GitError::SnapshotMismatch)?
        .trim()
        .to_owned();
    ensure_commit(&commit)?;
    if let crate::GitReference::Commit(expected) = &request.reference
        && !commit.eq_ignore_ascii_case(expected)
    {
        return Err(GitError::SnapshotMismatch);
    }
    let (file_count, checkout_bytes) = tree::inspect(repo, home, &commit, limits).await?;
    process::run(
        repo,
        home,
        None,
        limits,
        "pin commit",
        &["update-ref", "refs/heads/workspace", &commit],
    )
    .await?;
    let bundle = temporary.path().join("snapshot.bundle");
    let bundle_string = bundle.to_string_lossy();
    process::run(
        repo,
        home,
        None,
        limits,
        "export bundle",
        &["bundle", "create", &bundle_string, "refs/heads/workspace"],
    )
    .await?;
    let (sha256, bundle_bytes) = snapshot::digest(&bundle, limits.max_bundle_bytes)?;
    // Only the credential-free immutable artifact survives acquisition.
    fs::remove_dir_all(home)?;
    fs::remove_dir_all(repo)?;
    let manifest = snapshot::Manifest {
        repository: request.repository.as_str().to_owned(),
        commit,
        sha256,
        bundle_bytes,
        file_count,
        checkout_bytes,
    };
    Ok(Snapshot::new(temporary, manifest))
}
