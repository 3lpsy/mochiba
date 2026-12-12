use std::path::PathBuf;
use std::time::Duration;

use gatehouse_identity::{EnrollmentToken, VerifiedIdentity};
use orch_runtime::SecretString;

use crate::{ControlError, TlsConfig};

#[derive(Debug)]
pub struct EnrollmentOptions {
    pub endpoint: String,
    pub trusted_server_ca_pem: String,
    pub machine_name: String,
    pub bootstrap_token: EnrollmentToken,
    pub identity_directory: PathBuf,
    pub timeout: Duration,
    pub poll_interval: Duration,
}

impl EnrollmentOptions {
    pub(super) fn ensure_valid(&self) -> Result<(), ControlError> {
        ensure_origin(
            &self.endpoint,
            &self.machine_name,
            &self.trusted_server_ca_pem,
        )?;
        if self.timeout < Duration::from_secs(1)
            || self.timeout > Duration::from_hours(1)
            || self.poll_interval < Duration::from_millis(100)
            || self.poll_interval > Duration::from_mins(1)
        {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
}

#[derive(Debug)]
pub struct InstalledIdentity {
    pub endpoint: String,
    pub machine_name: String,
    pub server_ca_pem: String,
    pub certificate_pem: String,
    pub issuer_ca_pem: String,
    pub private_key_pem: SecretString,
    pub identity: VerifiedIdentity,
}

impl InstalledIdentity {
    pub fn tls_config(&self) -> TlsConfig {
        TlsConfig {
            endpoint: self.endpoint.clone(),
            server_ca_pem: self.server_ca_pem.as_bytes().to_vec(),
            client_certificate_pem: self.certificate_pem.as_bytes().to_vec(),
            client_private_key_pem: self.private_key_pem.clone(),
        }
    }
}

pub(super) fn ensure_origin(endpoint: &str, machine: &str, ca: &str) -> Result<(), ControlError> {
    let url = url::Url::parse(endpoint).map_err(|_| ControlError::Invalid)?;
    if url.scheme() != "https"
        || url.host_str().is_none()
        || url.path() != "/"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || machine.is_empty()
        || machine.len() > 128
        || !machine
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
        || ca.is_empty()
        || ca.len() > 65_536
    {
        return Err(ControlError::Invalid);
    }
    Ok(())
}
