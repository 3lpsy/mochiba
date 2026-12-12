use std::sync::Arc;

use rustls::{RootCertStore, ServerConfig, server::WebPkiClientVerifier};
use tonic::transport::{Certificate, Identity, ServerTlsConfig};

use crate::IdentityError;

/// Require client certificates chained to the dedicated orchestrator CA.
pub fn mtls_server_config(
    server_certificate_pem: &str,
    server_key_pem: &str,
    client_ca_pem: &str,
) -> Result<ServerConfig, IdentityError> {
    for value in [server_certificate_pem, server_key_pem, client_ca_pem] {
        if value.is_empty() || value.len() > 65_536 {
            return Err(IdentityError::Invalid);
        }
    }
    let certificates = rustls_pemfile::certs(&mut server_certificate_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| IdentityError::Invalid)?;
    let key = rustls_pemfile::private_key(&mut server_key_pem.as_bytes())
        .map_err(|_| IdentityError::Invalid)?
        .ok_or(IdentityError::Invalid)?;
    let mut roots = RootCertStore::empty();
    for certificate in rustls_pemfile::certs(&mut client_ca_pem.as_bytes()) {
        roots
            .add(certificate.map_err(|_| IdentityError::Invalid)?)
            .map_err(|_| IdentityError::Invalid)?;
    }
    if roots.is_empty() {
        return Err(IdentityError::Invalid);
    }
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider.clone())
        .build()
        .map_err(|_| IdentityError::Invalid)?;
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| IdentityError::Invalid)?
        .with_client_cert_verifier(verifier)
        .with_single_cert(certificates, key)
        .map_err(|_| IdentityError::Invalid)?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(config)
}

pub fn tonic_mtls_config(
    server_certificate_pem: &str,
    server_key_pem: &str,
    client_ca_pem: &str,
) -> Result<ServerTlsConfig, IdentityError> {
    mtls_server_config(server_certificate_pem, server_key_pem, client_ca_pem)?;
    Ok(ServerTlsConfig::new()
        .identity(Identity::from_pem(server_certificate_pem, server_key_pem))
        .client_ca_root(Certificate::from_pem(client_ca_pem)))
}
