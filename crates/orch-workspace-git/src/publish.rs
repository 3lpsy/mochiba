use crate::{
    GitCredentials, GitError, Limits, Repository, TrustedOrigin, auth,
    pinned_proxy::PinnedHttpsProxy, process,
};
use std::{net::SocketAddr, path::Path};

#[derive(Default)]
pub struct PushOptions {
    pub ca_pem: Option<Vec<u8>>,
    pub pinned_addrs: Option<Vec<SocketAddr>>,
}

/// Import the reviewed head into a clean bare repository before introducing the push credential.
pub async fn push_bundle(
    file: &Path,
    repository: &Repository,
    branch: &str,
    head: &str,
    credentials: GitCredentials,
) -> Result<(), GitError> {
    push_bundle_with_options(
        file,
        repository,
        branch,
        head,
        credentials,
        PushOptions::default(),
    )
    .await
}

/// Import the reviewed head into a clean bare repository and push over HTTPS with optional CA PEM and pinned addresses.
pub async fn push_bundle_with_options(
    file: &Path,
    repository: &Repository,
    branch: &str,
    head: &str,
    credentials: GitCredentials,
    options: PushOptions,
) -> Result<(), GitError> {
    crate::model::ensure_ref(branch)?;
    crate::model::ensure_commit(head)?;
    if repository.url.scheme() != "https" || branch == "HEAD" || branch.starts_with("refs/") {
        return Err(GitError::OriginDenied);
    }
    if let Some(ca) = &options.ca_pem {
        let text = std::str::from_utf8(ca)
            .map_err(|_| GitError::Invalid("CA certificate must be UTF-8 PEM"))?;
        if gatehouse_wire::ensure_ca_pem(text).is_err() {
            return Err(GitError::Invalid("CA certificate"));
        }
    }
    let limits = Limits::default();
    if std::fs::metadata(file)?.len() > limits.max_bundle_bytes {
        return Err(GitError::Limit);
    }
    let temp = tempfile::tempdir()?;
    let home = temp.path().join("home");
    let repo = temp.path().join("repo");
    std::fs::create_dir(&home)?;
    std::fs::create_dir(&repo)?;
    process::run(
        &repo,
        &home,
        None,
        &limits,
        "initialize publish",
        &["init", "--bare", "--object-format=sha1"],
    )
    .await?;
    process::run(
        &repo,
        &home,
        None,
        &limits,
        "import reviewed head",
        &[
            "-c",
            "protocol.file.allow=always",
            "fetch",
            "--no-tags",
            "--",
            &file.to_string_lossy(),
            "HEAD:refs/heads/review",
        ],
    )
    .await?;
    let observed = process::run(
        &repo,
        &home,
        None,
        &limits,
        "verify publish head",
        &["rev-parse", "refs/heads/review^{commit}"],
    )
    .await?;
    if std::str::from_utf8(&observed).ok().map(str::trim) != Some(head) {
        return Err(GitError::SnapshotMismatch);
    }
    let proxy = match options.pinned_addrs {
        Some(addrs) => Some(PinnedHttpsProxy::start(repository, addrs).await?),
        None => None,
    };
    let proxy_url = proxy.as_ref().map(PinnedHttpsProxy::proxy_url);
    let trust = TrustedOrigin {
        origin: repository.origin(),
        ca_pem: options.ca_pem,
        ssh_known_hosts: None,
    };
    let auth = auth::prepare(&home, repository, &trust, credentials, proxy_url.as_deref())?;
    process::run(
        &repo,
        &home,
        Some(&auth),
        &limits,
        "push reviewed head",
        &[
            "push",
            "--porcelain",
            "--no-verify",
            "--recurse-submodules=no",
            "--",
            repository.as_str(),
            &format!("{head}:refs/heads/{branch}"),
        ],
    )
    .await?;
    drop(proxy);
    Ok(())
}
