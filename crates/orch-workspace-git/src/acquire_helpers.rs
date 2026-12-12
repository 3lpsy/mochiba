use crate::GitError;
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(crate) fn normalize_trusted_origin(entry: &mut crate::TrustedOrigin) -> Result<(), GitError> {
    entry.origin = gatehouse_wire::workspace_git_origin(&entry.origin, true)
        .map_err(|_| GitError::Invalid("trusted Git origin"))?;
    if let Some(ca) = &entry.ca_pem {
        let text = std::str::from_utf8(ca)
            .map_err(|_| GitError::Invalid("CA certificate must be UTF-8 PEM"))?;
        if !entry.origin.starts_with("https://") || gatehouse_wire::ensure_ca_pem(text).is_err() {
            return Err(GitError::Invalid("CA certificate"));
        }
    }
    if let Some(known) = &entry.ssh_known_hosts
        && (!entry.origin.starts_with("ssh://")
            || gatehouse_wire::ensure_ssh_known_hosts(known).is_err())
    {
        return Err(GitError::Invalid("SSH known_hosts"));
    }
    Ok(())
}

pub fn private_root(root: &Path) -> Result<PathBuf, GitError> {
    let metadata = fs::symlink_metadata(root)?;
    if !root.is_absolute() || !metadata.is_dir() || metadata.file_type().is_symlink() {
        return Err(GitError::Invalid("private Git cache directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        if metadata.permissions().mode() & 0o077 != 0
            || metadata.uid() != nix::unistd::geteuid().as_raw()
        {
            return Err(GitError::Invalid(
                "Git cache must be owned by the executor with mode 0700",
            ));
        }
    }
    crate::storage::trusted_parent(root).map(|(path, _)| path)
}

pub(crate) fn temporary(root: &Path, prefix: &str) -> Result<tempfile::TempDir, GitError> {
    let mut builder = tempfile::Builder::new();
    builder.prefix(prefix);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    Ok(builder.tempdir_in(root)?)
}

#[cfg_attr(test, allow(clippy::unnecessary_wraps))]
pub(crate) fn fetch_arguments<'a>(
    url: &'a str,
    reference: &'a str,
    fixture: Option<&'a str>,
) -> Result<Vec<&'a str>, GitError> {
    if let Some(fixture) = fixture {
        #[cfg(test)]
        {
            return Ok(vec![
                "-c",
                "protocol.file.allow=always",
                "fetch",
                "--no-tags",
                "--no-recurse-submodules",
                "--",
                fixture,
                reference,
            ]);
        }
        #[cfg(not(test))]
        {
            let _ = fixture;
            return Err(GitError::Invalid("fixture transport unavailable"));
        }
    }
    Ok(vec![
        "fetch",
        "--no-tags",
        "--no-recurse-submodules",
        "--",
        url,
        reference,
    ])
}
