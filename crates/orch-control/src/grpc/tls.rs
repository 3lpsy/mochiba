use orch_runtime::SecretString;
use tonic::transport::{Certificate, ClientTlsConfig, Endpoint, Identity};

use crate::ControlError;

#[derive(Debug)]
pub struct TlsConfig {
    pub endpoint: String,
    pub server_ca_pem: Vec<u8>,
    pub client_certificate_pem: Vec<u8>,
    pub client_private_key_pem: SecretString,
}

impl TlsConfig {
    pub(super) fn endpoint(&self) -> Result<Endpoint, ControlError> {
        let url = url::Url::parse(&self.endpoint).map_err(|_| ControlError::Invalid)?;
        if url.scheme() != "https"
            || url.host_str().is_none()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.path() != "/"
            || self.server_ca_pem.is_empty()
            || self.server_ca_pem.len() > 65_536
            || self.client_certificate_pem.is_empty()
            || self.client_certificate_pem.len() > 65_536
            || self.client_private_key_pem.expose_secret().is_empty()
            || self.client_private_key_pem.expose_secret().len() > 65_536
        {
            return Err(ControlError::Invalid);
        }
        let tls = ClientTlsConfig::new()
            .ca_certificate(Certificate::from_pem(&self.server_ca_pem))
            .identity(Identity::from_pem(
                &self.client_certificate_pem,
                self.client_private_key_pem.expose_secret(),
            ))
            .domain_name(url.host_str().ok_or(ControlError::Invalid)?);
        Endpoint::from_shared(self.endpoint.clone())
            .map_err(|_| ControlError::Invalid)?
            .connect_timeout(std::time::Duration::from_secs(10))
            .tls_config(tls)
            .map_err(|_| ControlError::Invalid)
    }
}
