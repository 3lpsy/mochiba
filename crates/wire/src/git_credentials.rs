use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GitCredentialKind {
    HttpsToken,
    SshKey,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GitCredentialBinding {
    pub repository: String,
    pub kind: GitCredentialKind,
}

/// Secrets are serialized only inside the encrypted vault value, never public metadata.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GitCredentialValue {
    HttpsToken { username: String, token: String },
    SshKey { private_key: String },
}

pub fn canonical_git_repository(value: &str) -> Result<String, &'static str> {
    let url = url::Url::parse(value).map_err(|_| "Enter a full HTTPS or SSH repository URL.")?;
    if value.len() > 2048
        || value.trim() != value
        || value.chars().any(|c| c.is_control() || c.is_whitespace())
        || !matches!(url.scheme(), "https" | "ssh")
        || !url
            .host_str()
            .is_some_and(crate::workspace_git::is_valid_git_host)
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || (url.scheme() == "https" && !url.username().is_empty())
        || (url.scheme() == "ssh"
            && !url.username().is_empty()
            && !crate::workspace_git_trust::is_ssh_username(url.username()))
        || url.path().trim_matches('/').is_empty()
        || url.port() == Some(0)
    {
        return Err(
            "Use a full HTTPS or SSH repository URL without embedded secrets, query, or fragment.",
        );
    }
    Ok(url.to_string())
}
pub fn git_credential_recipient(repository: &str) -> Result<String, &'static str> {
    Ok(format!(
        "git:{}",
        hex::encode(Sha256::digest(
            canonical_git_repository(repository)?.as_bytes()
        ))
    ))
}
impl GitCredentialBinding {
    pub fn ensure_valid(&self) -> Result<(), &'static str> {
        let repository = canonical_git_repository(&self.repository)?;
        if repository != self.repository {
            return Err("Repository URL must be canonical.");
        }
        if !(matches!(self.kind, GitCredentialKind::HttpsToken)
            && repository.starts_with("https://")
            || matches!(self.kind, GitCredentialKind::SshKey) && repository.starts_with("ssh://"))
        {
            return Err("The repository URL must match the Git authentication type.");
        }
        Ok(())
    }
}
impl GitCredentialValue {
    pub fn ensure_kind(&self, expected: GitCredentialKind) -> Result<(), &'static str> {
        match self {
            Self::HttpsToken { username, token }
                if expected == GitCredentialKind::HttpsToken
                    && !username.is_empty()
                    && username.len() <= 256
                    && username.bytes().all(|b| b.is_ascii_graphic() && b != b':')
                    && !token.is_empty()
                    && token.len() <= 32768
                    && token.bytes().all(|b| b.is_ascii_graphic()) =>
            {
                Ok(())
            }
            Self::SshKey { private_key }
                if expected == GitCredentialKind::SshKey
                    && private_key.len() <= 60000
                    && !private_key.contains('\0')
                    && [
                        "OPENSSH PRIVATE KEY",
                        "RSA PRIVATE KEY",
                        "EC PRIVATE KEY",
                        "PRIVATE KEY",
                    ]
                    .iter()
                    .any(|kind| {
                        private_key
                            .trim()
                            .starts_with(&format!("-----BEGIN {kind}-----"))
                            && private_key
                                .trim()
                                .ends_with(&format!("-----END {kind}-----"))
                    }) =>
            {
                Ok(())
            }
            _ => Err("Invalid Git credential value or authentication type."),
        }
    }
}
#[cfg(test)]
mod tests;
