use crate::GitError;
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Repository {
    pub(crate) url: url::Url,
}
impl Repository {
    pub fn parse(value: &str) -> Result<Self, GitError> {
        gatehouse_wire::workspace_git_origin(value, false).map_err(|_| {
            GitError::Invalid("use an HTTPS or SSH repository URL without embedded secrets")
        })?;
        let url = url::Url::parse(value).map_err(|_| GitError::Invalid("repository URL"))?;
        Ok(Self { url })
    }
    pub fn as_str(&self) -> &str {
        self.url.as_str()
    }
    pub fn origin(&self) -> String {
        format!(
            "{}://{}:{}",
            self.url.scheme(),
            self.url.host_str().unwrap_or_default().to_ascii_lowercase(),
            self.url
                .port()
                .unwrap_or(if self.url.scheme() == "ssh" { 22 } else { 443 })
        )
    }
}
#[derive(Clone, Debug)]
pub enum GitReference {
    DefaultBranch,
    Branch(String),
    Tag(String),
    Commit(String),
}
impl GitReference {
    pub fn ensure_valid(&self) -> Result<(), GitError> {
        self.refspec().map(|_| ())
    }

    pub(crate) fn refspec(&self) -> Result<String, GitError> {
        Ok(format!(
            "{}:refs/gatehouse/source",
            match self {
                Self::DefaultBranch => "HEAD".to_owned(),
                Self::Branch(name) => {
                    ensure_ref(name)?;
                    format!("refs/heads/{name}")
                }
                Self::Tag(name) => {
                    ensure_ref(name)?;
                    format!("refs/tags/{name}")
                }
                Self::Commit(id) => {
                    ensure_commit(id)?;
                    id.clone()
                }
            }
        ))
    }
}
#[derive(Clone, Debug)]
pub struct AcquisitionRequest {
    pub repository: Repository,
    pub reference: GitReference,
    pub ca_pem: Option<Vec<u8>>,
    pub ssh_known_hosts: Option<String>,
}
#[derive(Clone, Debug)]
pub struct TrustedOrigin {
    pub origin: String,
    pub ca_pem: Option<Vec<u8>>,
    pub ssh_known_hosts: Option<String>,
}
#[derive(Clone, Debug)]
pub struct AcquisitionPolicy {
    pub trusted_origins: Vec<TrustedOrigin>,
    pub limits: Limits,
}
#[derive(Clone, Debug)]
pub struct Limits {
    pub max_bundle_bytes: u64,
    pub max_checkout_bytes: u64,
    pub max_files: usize,
    pub timeout: Duration,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_bundle_bytes: 64 * 1024 * 1024,
            max_checkout_bytes: 256 * 1024 * 1024,
            max_files: 50_000,
            timeout: Duration::from_mins(2),
        }
    }
}
impl Limits {
    pub(crate) fn ensure_valid(&self) -> Result<(), GitError> {
        if !(1024..=512 * 1024 * 1024).contains(&self.max_bundle_bytes)
            || self.max_checkout_bytes == 0
            || self.max_checkout_bytes > 2 * 1024 * 1024 * 1024
            || self.max_files == 0
            || self.max_files > 100_000
            || self.timeout.is_zero()
            || self.timeout > Duration::from_mins(5)
        {
            return Err(GitError::Invalid("acquisition limits"));
        }
        Ok(())
    }
    pub(crate) fn disk_limit(&self) -> u64 {
        self.max_bundle_bytes
            .saturating_mul(4)
            .saturating_add(self.max_checkout_bytes)
    }
}
pub(crate) fn ensure_commit(value: &str) -> Result<(), GitError> {
    if value.len() != 40 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(GitError::Invalid("full SHA-1 commit ID required"));
    }
    Ok(())
}
#[allow(clippy::case_sensitive_file_extension_comparisons)] // Git ref suffixes are case-sensitive.
pub(crate) fn ensure_ref(value: &str) -> Result<(), GitError> {
    if value.is_empty()
        || value.len() > 256
        || value.starts_with(['-', '/'])
        || value.ends_with(['.', '/'])
        || value.contains("..")
        || value.contains("@{")
        || value == "@"
        || value
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
        || value
            .split('/')
            .any(|s| s.is_empty() || s.starts_with('.') || s.ends_with(".lock"))
    {
        return Err(GitError::Invalid("Git branch or tag name"));
    }
    Ok(())
}
pub(crate) fn is_name(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && !value.starts_with(['-', '.'])
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}
