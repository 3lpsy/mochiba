use crate::{GitError, Repository, TrustedOrigin};
use base64::Engine;
use std::fmt::Write as _;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub enum GitCredentials {
    Anonymous,
    HttpsToken {
        username: Zeroizing<String>,
        token: Zeroizing<String>,
    },
    SshKey {
        private_key: Zeroizing<String>,
    },
}
#[async_trait::async_trait]
pub trait CredentialSource: Send + Sync {
    /// Authorize the complete repository and operation before exposing ephemeral material.
    async fn resolve(&self, repository: &Repository) -> Result<GitCredentials, GitError>;
}
pub(crate) struct AuthFiles {
    pub config: PathBuf,
    pub ssh_command: Option<String>,
}
pub(crate) fn prepare(
    home: &Path,
    repository: &Repository,
    trust: &TrustedOrigin,
    credentials: GitCredentials,
    https_proxy: Option<&str>,
) -> Result<AuthFiles, GitError> {
    let mut config = Zeroizing::new(String::new());
    let mut ssh_command = None;
    let mut has_identity = false;
    match (repository.url.scheme(), credentials) {
        ("https" | "ssh", GitCredentials::Anonymous) => {}
        ("https", GitCredentials::HttpsToken { username, token }) => {
            if username.is_empty()
                || token.is_empty()
                || username.len() > 256
                || token.len() > 65_536
                || username.contains(['\0', '\n', '\r', ':'])
                || token.contains(['\0', '\n', '\r'])
            {
                return Err(GitError::CredentialDenied);
            }
            let raw = Zeroizing::new(format!("{}:{}", username.as_str(), token.as_str()));
            let encoded =
                Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(raw.as_bytes()));
            let _ = write!(
                config,
                "[http {}]\n\textraHeader = {}\n",
                quote(repository.as_str().trim_end_matches('/')),
                quote(&format!("Authorization: Basic {}", encoded.as_str()))
            );
        }
        ("ssh", GitCredentials::SshKey { private_key }) => {
            if private_key.len() > 65_536
                || !private_key.contains("PRIVATE KEY")
                || private_key.contains('\0')
            {
                return Err(GitError::CredentialDenied);
            }
            let key_bytes = if private_key.ends_with('\n') {
                Zeroizing::new(private_key.as_bytes().to_vec())
            } else {
                Zeroizing::new(format!("{}\n", private_key.as_str()).into_bytes())
            };
            write_private(&home.join("identity"), &key_bytes)?;
            has_identity = true;
        }
        _ => return Err(GitError::CredentialDenied),
    }
    if repository.url.scheme() == "https" {
        if let Some(ca) = &trust.ca_pem {
            let text = std::str::from_utf8(ca).map_err(|_| GitError::Invalid("CA certificate"))?;
            gatehouse_wire::ensure_ca_pem(text).map_err(|_| GitError::Invalid("CA certificate"))?;
            let path = home.join("ca.pem");
            write_private(&path, ca)?;
            let _ = write!(
                config,
                "[http]\n\tsslCAInfo = {}\n",
                quote(&path.to_string_lossy())
            );
        }
        if let Some(proxy) = https_proxy {
            let _ = write!(config, "[http]\n\tproxy = {}\n", quote(proxy));
        }
    } else {
        let known = trust
            .ssh_known_hosts
            .as_deref()
            .ok_or(GitError::Invalid("SSH host keys must be pinned"))?;
        gatehouse_wire::ensure_ssh_known_hosts(known)
            .map_err(|_| GitError::Invalid("SSH host keys must be pinned"))?;
        let path = home.join("known_hosts");
        write_private(&path, known.as_bytes())?;
        let identity = if has_identity {
            format!(" -i {}", shell_quote(&home.join("identity")))
        } else {
            String::new()
        };
        ssh_command = Some(format!(
            "/usr/bin/ssh -F /dev/null -o BatchMode=yes -o StrictHostKeyChecking=yes -o UpdateHostKeys=no -o GlobalKnownHostsFile=/dev/null -o UserKnownHostsFile={} -o IdentityAgent=none -o IdentityFile=none -o IdentitiesOnly=yes -o PasswordAuthentication=no -o KbdInteractiveAuthentication=no -o ClearAllForwardings=yes -o PermitLocalCommand=no -o ProxyCommand=none -o ProxyJump=none{}",
            shell_quote(&path),
            identity
        ));
    }
    let path = home.join("gitconfig");
    write_private(&path, config.as_bytes())?;
    Ok(AuthFiles {
        config: path,
        ssh_command,
    })
}
pub(crate) fn write_private(path: &Path, bytes: &[u8]) -> Result<(), GitError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)?.write_all(bytes)?;
    Ok(())
}
fn quote(value: &str) -> String {
    format!(
        "\"{}\"",
        value
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('\n', "\\n")
            .replace('\t', "\\t")
    )
}
fn shell_quote(path: &Path) -> String {
    format!("'{}'", path.to_string_lossy().replace('\'', "'\\''"))
}
