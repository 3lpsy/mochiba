use rcgen::{CertificateParams, CertificateSigningRequestParams, DistinguishedName, KeyPair};
use rustls::pki_types::{CertificateSigningRequestDer, pem::PemObject};
use x509_parser::{certification_request::X509CertificationRequest, prelude::FromDer};

use crate::{IdentityError, PrivateKeyPem};

#[derive(Debug)]
pub struct CertificateRequest {
    pub private_key_pem: PrivateKeyPem,
    pub certificate_request_pem: String,
}

/// Generate a proof-of-possession request; only Gatehouse assigns certificate identity.
pub fn generate_csr() -> Result<CertificateRequest, IdentityError> {
    let key = KeyPair::generate().map_err(|_| IdentityError::Unavailable)?;
    let mut params = CertificateParams::default();
    params.distinguished_name = DistinguishedName::new();
    let request = params
        .serialize_request(&key)
        .map_err(|_| IdentityError::Invalid)?;
    Ok(CertificateRequest {
        private_key_pem: PrivateKeyPem::new(key.serialize_pem()),
        certificate_request_pem: request.pem().map_err(|_| IdentityError::Invalid)?,
    })
}

pub(crate) fn parse_request(pem: &str) -> Result<CertificateSigningRequestParams, IdentityError> {
    if pem.is_empty()
        || pem.len() > 16_384
        || !pem
            .trim()
            .starts_with("-----BEGIN CERTIFICATE REQUEST-----")
        || !pem.trim().ends_with("-----END CERTIFICATE REQUEST-----")
        || pem.matches("-----BEGIN ").count() != 1
        || pem.matches("-----END ").count() != 1
    {
        return Err(IdentityError::Invalid);
    }
    let der = CertificateSigningRequestDer::from_pem_slice(pem.as_bytes())
        .map_err(|_| IdentityError::Invalid)?;
    let (remaining, request) =
        X509CertificationRequest::from_der(&der).map_err(|_| IdentityError::Invalid)?;
    if !remaining.is_empty()
        || !request.certification_request_info.attributes().is_empty()
        || request
            .certification_request_info
            .subject
            .iter()
            .next()
            .is_some()
    {
        return Err(IdentityError::Invalid);
    }
    request
        .verify_signature()
        .map_err(|_| IdentityError::Unauthorized)?;
    CertificateSigningRequestParams::from_der(&der).map_err(|_| IdentityError::Invalid)
}

/// Refuse corrupted or substituted pending enrollment material before contacting Gatehouse.
pub fn ensure_request_key(csr_pem: &str, private_key_pem: &str) -> Result<(), IdentityError> {
    use rcgen::PublicKeyData;
    if private_key_pem.is_empty() || private_key_pem.len() > 16_384 {
        return Err(IdentityError::Invalid);
    }
    let request = parse_request(csr_pem)?;
    let key = KeyPair::from_pem(private_key_pem).map_err(|_| IdentityError::Invalid)?;
    if request.public_key.subject_public_key_info() != key.subject_public_key_info() {
        return Err(IdentityError::Unauthorized);
    }
    Ok(())
}
