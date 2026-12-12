use std::io::Write;
use std::path::Path;

use base64::Engine;
use gatehouse_wire::{CredentialLease, CredentialPurpose};
use tempfile::TempDir;
use zeroize::Zeroizing;

use crate::{CredentialBroker, SecretError, SessionCredentialScope};

/// Engine-only Docker configuration. Never mount this directory into a harness.
#[derive(Debug)]
pub struct RegistryCredentials {
    directory: TempDir,
}

impl RegistryCredentials {
    /// The lease recipient is the exact registry host[:port], without a scheme or path.
    pub fn redeem(
        broker: &dyn CredentialBroker,
        lease: &CredentialLease,
        scope: &SessionCredentialScope,
        username: &str,
        now: u64,
    ) -> Result<Self, SecretError> {
        let registry = &lease.recipient;
        let parsed =
            url::Url::parse(&format!("https://{registry}")).map_err(|_| SecretError::Invalid)?;
        if lease.purpose != CredentialPurpose::RegistryPull
            || registry.contains('/')
            || parsed.host_str().is_none()
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.query().is_some()
            || parsed.fragment().is_some()
            || username.is_empty()
            || username.len() > 256
            || username.contains([':', '\0', '\n', '\r'])
            || now >= lease.expires_at_unix_seconds
        {
            return Err(SecretError::Invalid);
        }
        let password = broker.redeem(lease, scope, now)?;
        if password.expose_secret().is_empty() || password.expose_secret().len() > 65_536 {
            return Err(SecretError::Invalid);
        }
        let plaintext = Zeroizing::new(format!("{username}:{}", password.expose_secret()));
        let auth =
            Zeroizing::new(base64::engine::general_purpose::STANDARD.encode(plaintext.as_bytes()));
        // Host and base64 alphabets are validated; JSON escaping still handles host spelling.
        let host_json = serde_json::to_string(registry).map_err(|_| SecretError::Invalid)?;
        let config = Zeroizing::new(format!(
            "{{\"auths\":{{{host_json}:{{\"auth\":\"{}\"}}}}}}",
            *auth
        ));
        let directory = tempfile::Builder::new()
            .prefix("orch-registry-")
            .tempdir()
            .map_err(|_| SecretError::Unavailable)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
                .map_err(|_| SecretError::Unavailable)?;
        }
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(directory.path().join("config.json"))
            .map_err(|_| SecretError::Unavailable)?;
        file.write_all(config.as_bytes())
            .map_err(|_| SecretError::Unavailable)?;
        Ok(Self { directory })
    }

    pub fn config_directory(&self) -> &Path {
        self.directory.path()
    }
}
