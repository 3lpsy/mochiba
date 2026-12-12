use mochiba_state::{GitHostKind, RemoteAssetFetchPolicy, ServerError};
use url::Url;

use crate::validation::ensure_optional_subpath;

/// Validated OCI reference components with an explicit registry host and pinned digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OciReference {
    pub scheme: &'static str,
    pub host: String,
    pub port: u16,
    pub repository: String,
    pub digest: String,
}

impl OciReference {
    pub(crate) fn authority(&self) -> String {
        let default_port = if self.scheme == "http" { 80 } else { 443 };
        if self.port == default_port {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }
}

pub(crate) fn ensure_url(raw: &str, policy: &RemoteAssetFetchPolicy) -> Result<Url, ServerError> {
    let url = Url::parse(raw).map_err(|_| ServerError::Invalid)?;
    let scheme_ok =
        url.scheme() == "https" || (policy.allow_insecure_http && url.scheme() == "http");
    let host = url.host_str().ok_or(ServerError::Invalid)?;
    let port = url.port_or_known_default().ok_or(ServerError::Invalid)?;
    if raw.len() > 4096
        || !scheme_ok
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !policy.is_port_allowed(host, port)
    {
        return Err(ServerError::Invalid);
    }
    Ok(url)
}

pub(crate) fn git_archive_url(
    repository: &str,
    revision: &str,
    path: &str,
    policy: &RemoteAssetFetchPolicy,
) -> Result<Url, ServerError> {
    let repo = ensure_url(repository, policy)?;
    if repo.query().is_some() {
        return Err(ServerError::Invalid);
    }
    ensure_git_revision(revision)?;
    ensure_optional_subpath(path)?;
    let repository_path = repo.path().trim_matches('/').trim_end_matches(".git");
    let segments: Vec<_> = repository_path.split('/').collect();
    if segments.len() < 2
        || segments.iter().any(|segment| {
            segment.is_empty()
                || *segment == "."
                || *segment == ".."
                || !segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
    {
        return Err(ServerError::Invalid);
    }
    let host = repo.host_str().ok_or(ServerError::Invalid)?;
    let port = repo.port_or_known_default().ok_or(ServerError::Invalid)?;
    let authority = match repo.port() {
        Some(custom) => format!("{host}:{custom}"),
        None => host.to_owned(),
    };
    let scheme = repo.scheme();
    let locator = if host.eq_ignore_ascii_case("github.com") && port == 443 {
        format!("https://codeload.github.com/{repository_path}/tar.gz/{revision}")
    } else if host.eq_ignore_ascii_case("gitlab.com") && port == 443 {
        format!("https://gitlab.com/{repository_path}/-/archive/{revision}/archive.tar.gz")
    } else {
        match policy.git_host_kind(host, port) {
            Some(GitHostKind::ForgejoGitea) => {
                format!("{scheme}://{authority}/{repository_path}/archive/{revision}.tar.gz")
            }
            Some(GitHostKind::GitLab) => {
                format!(
                    "{scheme}://{authority}/{repository_path}/-/archive/{revision}/archive.tar.gz"
                )
            }
            None => return Err(ServerError::Invalid),
        }
    };
    ensure_url(&locator, policy)
}

pub(crate) fn parse_oci_reference(
    reference: &str,
    policy: &RemoteAssetFetchPolicy,
) -> Result<OciReference, ServerError> {
    orch_image_ref::ensure_digest_pinned(reference).map_err(|_| ServerError::Invalid)?;
    let (name, digest_hex) = reference
        .split_once("@sha256:")
        .ok_or(ServerError::Invalid)?;
    let (registry, remainder) = name.split_once('/').ok_or(ServerError::Invalid)?;
    if !(registry.contains('.') || registry.contains(':') || registry == "localhost") {
        return Err(ServerError::Invalid);
    }
    let (host, port) = if let Some((h, p)) = registry.rsplit_once(':') {
        let port = p.parse::<u16>().map_err(|_| ServerError::Invalid)?;
        if port == 0 {
            return Err(ServerError::Invalid);
        }
        (h, port)
    } else {
        (registry, 443)
    };
    if !policy.is_port_allowed(host, port) {
        return Err(ServerError::Invalid);
    }
    let repository = match remainder.rfind(':') {
        Some(idx) if remainder.rfind('/').is_none_or(|slash| idx > slash) => &remainder[..idx],
        _ => remainder,
    };
    if repository.is_empty() {
        return Err(ServerError::Invalid);
    }
    let scheme = if policy.allow_insecure_http && port != 443 {
        "http"
    } else {
        "https"
    };
    Ok(OciReference {
        scheme,
        host: host.to_owned(),
        port,
        repository: repository.to_owned(),
        digest: format!("sha256:{digest_hex}"),
    })
}

fn ensure_git_revision(revision: &str) -> Result<(), ServerError> {
    if revision.is_empty()
        || revision.len() > 128
        || revision.starts_with('/')
        || revision.ends_with('/')
        || revision.contains("//")
        || revision.contains('\0')
        || revision.chars().any(char::is_whitespace)
    {
        return Err(ServerError::Invalid);
    }
    if revision.split('/').any(|part| {
        part.is_empty()
            || part == "."
            || part == ".."
            || !part
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    }) {
        return Err(ServerError::Invalid);
    }
    Ok(())
}

pub(crate) fn is_public(address: std::net::IpAddr) -> bool {
    match address {
        std::net::IpAddr::V4(v) => {
            !(v.is_private()
                || v.is_loopback()
                || v.is_link_local()
                || v.is_broadcast()
                || v.is_documentation()
                || v.is_unspecified()
                || v.is_multicast()
                || v.octets()[0] == 0
                || v.octets()[0] >= 240
                || (v.octets()[0] == 100 && (64..=127).contains(&v.octets()[1]))
                || (v.octets()[0] == 192 && v.octets()[1] == 0 && v.octets()[2] == 0)
                || (v.octets()[0] == 192 && v.octets()[1] == 88 && v.octets()[2] == 99)
                || (v.octets()[0] == 198 && matches!(v.octets()[1], 18 | 19)))
        }
        std::net::IpAddr::V6(v) => v.to_ipv4_mapped().map_or_else(
            || {
                (v.segments()[0] & 0xe000) == 0x2000
                    && !(v.segments()[0] == 0x2001
                        && (v.segments()[1] < 0x0200 || v.segments()[1] == 0x0db8))
                    && v.segments()[0] != 0x2002
            },
            |v| is_public(std::net::IpAddr::V4(v)),
        ),
    }
}
