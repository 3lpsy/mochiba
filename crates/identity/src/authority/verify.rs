use std::sync::Arc;
use std::time::Duration;

use rustls::{
    RootCertStore,
    pki_types::{CertificateDer, UnixTime},
    server::WebPkiClientVerifier,
};
use sha2::{Digest, Sha256};
use x509_parser::extensions::GeneralName;

use super::model::{IdentityAuthority, ensure_validity};
use crate::{IdentityError, MachineIdentity, VerifiedIdentity};

impl IdentityAuthority {
    /// Accept only the leaf obtained from an authenticated TLS connection, which proves possession.
    /// Verify chain and client-auth usage, then extract the exact Gatehouse SAN binding.
    pub fn verify_peer(&self, der: &[u8], now: u64) -> Result<VerifiedIdentity, IdentityError> {
        verify_certificate(&self.certificate_der, der, now)
    }
}

fn verify_certificate(
    ca_der: &[u8],
    der: &[u8],
    now: u64,
) -> Result<VerifiedIdentity, IdentityError> {
    let (_, ca) =
        x509_parser::parse_x509_certificate(ca_der).map_err(|_| IdentityError::Invalid)?;
    ensure_validity(&ca, now)?;
    if der.is_empty() || der.len() > 16_384 {
        return Err(IdentityError::Invalid);
    }
    let (remaining, certificate) =
        x509_parser::parse_x509_certificate(der).map_err(|_| IdentityError::Invalid)?;
    if !remaining.is_empty() {
        return Err(IdentityError::Invalid);
    }
    ensure_validity(&certificate, now)?;
    let mut roots = RootCertStore::empty();
    roots
        .add(CertificateDer::from(ca_der.to_vec()))
        .map_err(|_| IdentityError::Invalid)?;
    let verifier = WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        Arc::new(rustls::crypto::ring::default_provider()),
    )
    .build()
    .map_err(|_| IdentityError::Invalid)?;
    verifier
        .verify_client_cert(
            &CertificateDer::from(der),
            &[],
            UnixTime::since_unix_epoch(Duration::from_secs(now)),
        )
        .map_err(|_| IdentityError::Unauthorized)?;
    if certificate
        .basic_constraints()
        .map_err(|_| IdentityError::Invalid)?
        .is_none_or(|extension| extension.value.ca)
        || certificate
            .key_usage()
            .map_err(|_| IdentityError::Invalid)?
            .is_none_or(|extension| extension.value.flags != 1)
    {
        return Err(IdentityError::Unauthorized);
    }
    let usage = certificate
        .extended_key_usage()
        .map_err(|_| IdentityError::Invalid)?
        .ok_or(IdentityError::Unauthorized)?
        .value;
    if !usage.client_auth
        || usage.any
        || usage.server_auth
        || usage.code_signing
        || usage.email_protection
        || usage.time_stamping
        || usage.ocsp_signing
        || !usage.other.is_empty()
    {
        return Err(IdentityError::Unauthorized);
    }
    let names = &certificate
        .subject_alternative_name()
        .map_err(|_| IdentityError::Invalid)?
        .ok_or(IdentityError::Unauthorized)?
        .value
        .general_names;
    let [GeneralName::URI(uri)] = names.as_slice() else {
        return Err(IdentityError::Unauthorized);
    };
    Ok(VerifiedIdentity {
        binding: MachineIdentity::from_san_uri(uri)?,
        fingerprint_sha256: hex::encode(Sha256::digest(der)),
        serial_hex: hex::encode(certificate.raw_serial()),
        expires_at_unix_seconds: u64::try_from(certificate.validity().not_after.timestamp())
            .map_err(|_| IdentityError::Invalid)?,
    })
}

/// Validate an issued certificate and its private-key binding before installing client identity.
pub fn verify_issued_certificate(
    certificate_pem: &str,
    ca_pem: &str,
    private_key_pem: &str,
    now: u64,
) -> Result<VerifiedIdentity, IdentityError> {
    use rcgen::{KeyPair, PublicKeyData};
    for material in [certificate_pem, ca_pem, private_key_pem] {
        if material.is_empty() || material.len() > 65_536 {
            return Err(IdentityError::Invalid);
        }
    }
    let certificates = rustls_pemfile::certs(&mut certificate_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| IdentityError::Invalid)?;
    let roots = rustls_pemfile::certs(&mut ca_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| IdentityError::Invalid)?;
    if certificates.len() != 1 || roots.len() != 1 {
        return Err(IdentityError::Invalid);
    }
    let key = KeyPair::from_pem(private_key_pem).map_err(|_| IdentityError::Invalid)?;
    let (_, certificate) = x509_parser::parse_x509_certificate(&certificates[0])
        .map_err(|_| IdentityError::Invalid)?;
    if certificate.public_key().raw != key.subject_public_key_info() {
        return Err(IdentityError::Unauthorized);
    }
    verify_certificate(&roots[0], &certificates[0], now)
}
