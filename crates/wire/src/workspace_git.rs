use crate::{EnsureValid, ValidationErrors, validation::ValidationBuilder};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitSource {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<crate::GitWorktree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<WorkspaceGitCredential>,
    pub repository: String,
    pub reference: String,
    pub expected_commit: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_known_hosts: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ca_pem: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<crate::WorkspaceGitArtifact>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceGitCredential {
    pub credential_id: String,
    pub connection_id: crate::RequestId,
    pub expires_at_unix_seconds: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspacePrepared {
    pub workspace_id: String,
    pub placement_id: String,
    pub generation: u64,
    pub commit: String,
}
impl EnsureValid for WorkspacePrepared {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        for (name, value) in [
            ("workspace_id", &self.workspace_id),
            ("placement_id", &self.placement_id),
        ] {
            v.require(
                !value.is_empty()
                    && value.len() <= 128
                    && value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                name,
                "invalid",
                "requires an ASCII identifier",
            );
        }
        v.require(
            self.generation > 0,
            "generation",
            "invalid",
            "must be positive",
        );
        v.require(
            is_commit(&self.commit),
            "commit",
            "invalid",
            "requires a full commit ID",
        );
        v.finish()
    }
}
impl EnsureValid for WorkspaceGitSource {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        if let Some(tree) = &self.worktree {
            v.require(
                crate::is_git_ref(&tree.branch)
                    && tree.branch != "HEAD"
                    && !tree.branch.starts_with("refs/")
                    && !tree.pool.is_empty()
                    && tree.pool.len() == 64
                    && tree.pool.bytes().all(|b| b.is_ascii_hexdigit()),
                "worktree",
                "invalid",
                "invalid branch or object pool",
            );
        }
        if let Some(credential) = &self.credential {
            v.merge(
                credential.connection_id.ensure_valid(),
                "credential.connection_id",
            );
            v.require(
                !credential.credential_id.is_empty()
                    && credential.credential_id.len() <= 128
                    && credential
                        .credential_id
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "credential.id",
                "invalid",
                "requires an ASCII identifier",
            );
            v.require(
                credential.expires_at_unix_seconds > 0 && self.artifact.is_none(),
                "credential",
                "invalid",
                "requires an expiry and orchestrator acquisition",
            );
        }

        let origin = workspace_git_origin(&self.repository, false);
        v.require(
            origin.is_ok(),
            "repository",
            "invalid",
            "requires an HTTPS or SSH repository without embedded secrets",
        );
        if let Some(known_hosts) = &self.ssh_known_hosts {
            v.require(
                origin.as_ref().is_ok_and(|o| o.starts_with("ssh://")),
                "ssh_known_hosts",
                "invalid",
                "SSH known_hosts requires an SSH repository",
            );
            v.merge(
                crate::ensure_ssh_known_hosts(known_hosts),
                "ssh_known_hosts",
            );
        }
        if let Some(ca_pem) = &self.ca_pem {
            v.require(
                origin.as_ref().is_ok_and(|o| o.starts_with("https://")),
                "ca_pem",
                "invalid",
                "custom CA certificates require an HTTPS repository",
            );
            v.merge(crate::ensure_ca_pem(ca_pem), "ca_pem");
        }
        if let Some(artifact) = &self.artifact {
            v.merge(artifact.ensure_valid(), "artifact");
            v.require(
                artifact.manifest.repository == self.repository
                    && self
                        .expected_commit
                        .as_ref()
                        .is_none_or(|commit| commit == &artifact.manifest.commit),
                "artifact",
                "invalid",
                "artifact source mismatch",
            );
        }
        let reference = &self.reference;
        v.require(
            crate::is_git_ref(reference),
            "reference",
            "invalid",
            "invalid Git reference",
        );
        v.require(
            self.expected_commit
                .as_ref()
                .is_none_or(|commit| is_commit(commit)),
            "expected_commit",
            "invalid",
            "requires a full commit ID",
        );
        v.finish()
    }
}
fn is_commit(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit())
}
/// Canonical comparison key; exact origin trust is administrator configuration.
pub fn workspace_git_origin(value: &str, is_origin: bool) -> Result<String, ValidationErrors> {
    let url = url::Url::parse(value).ok();
    let mut v = ValidationBuilder::default();
    let valid = url.as_ref().is_some_and(|url| {
        let scheme = url.scheme();
        let is_https = scheme == "https";
        let is_ssh = scheme == "ssh";
        let user_ok = if is_https || is_origin {
            url.username().is_empty()
        } else {
            url.username().is_empty() || crate::workspace_git_trust::is_ssh_username(url.username())
        };
        let path_ok = if is_origin {
            matches!(url.path(), "" | "/")
        } else {
            !url.path().trim_matches('/').is_empty()
        };
        (is_https || is_ssh)
            && url.host_str().is_some_and(is_valid_git_host)
            && url.port() != Some(0)
            && user_ok
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none()
            && path_ok
    });
    v.require(
        valid
            && value.len() <= 2048
            && !value.starts_with('-')
            && value.trim() == value
            && !value.chars().any(|c| c.is_control() || c.is_whitespace()),
        "url",
        "invalid",
        "requires an HTTPS or SSH URL without embedded secrets",
    );
    v.finish()?;
    let url = url.expect("validated URL");
    let scheme = url.scheme();
    let host = url.host_str().expect("validated host").to_ascii_lowercase();
    let port = url.port().unwrap_or(if scheme == "ssh" { 22 } else { 443 });
    Ok(format!("{scheme}://{host}:{port}"))
}

pub(crate) fn is_valid_git_host(host: &str) -> bool {
    !host.is_empty()
        && host.len() <= 255
        && !host.starts_with('-')
        && !host.chars().any(|c| c.is_whitespace() || c.is_control())
        && (host.starts_with('[')
            && host.ends_with(']')
            && host.len() > 2
            && host[1..host.len() - 1]
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b":.".contains(&b))
            || host
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b)))
}
