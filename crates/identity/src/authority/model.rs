use std::fs::File;
use std::path::Path;

use base64::{Engine, engine::general_purpose::STANDARD};
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PublicKeyData,
};
use rustls::pki_types::CertificateDer;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::files::{load_bundle, lock_directory, store_bundle};
use crate::{IdentityError, VerifiedIdentity};

pub struct IdentityAuthority {
    pub(super) issuer: Issuer<'static, KeyPair>,
    pub(super) certificate_der: Vec<u8>,
    certificate_pem: String,
    _lock: File,
}

#[derive(Debug, Clone)]
pub struct IssuedCertificate {
    pub certificate_pem: String,
    pub certificate_der: Vec<u8>,
    pub identity: VerifiedIdentity,
}

impl IdentityAuthority {
    /// Load a stable signing identity; missing or malformed material is never silently replaced.
    pub fn load_or_create(directory: impl AsRef<Path>, now: u64) -> Result<Self, IdentityError> {
        let directory = directory.as_ref();
        let lock = lock_directory(directory)?;
        let path = directory.join("authority.pem");
        let bundle = if let Some(bundle) = load_bundle(&path)? {
            bundle
        } else {
            let key = KeyPair::generate().map_err(|_| IdentityError::Unavailable)?;
            let mut params = CertificateParams::default();
            params.not_before = timestamp(now.saturating_sub(60))?;
            params.not_after = timestamp(
                now.checked_add(10 * 365 * 86_400)
                    .ok_or(IdentityError::Invalid)?,
            )?;
            params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
            params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
            params.distinguished_name = DistinguishedName::new();
            params
                .distinguished_name
                .push(DnType::CommonName, "Gatehouse orchestrator authority");
            let certificate = params
                .self_signed(&key)
                .map_err(|_| IdentityError::Invalid)?;
            let bundle = Zeroizing::new(format!("{}{}", key.serialize_pem(), certificate.pem()));
            store_bundle(&path, &bundle)?;
            bundle
        };
        let key = KeyPair::from_pem(&bundle).map_err(|_| IdentityError::Invalid)?;
        let certificates = rustls_pemfile::certs(&mut bundle.as_bytes())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| IdentityError::Invalid)?;
        if certificates.len() != 1 {
            return Err(IdentityError::Invalid);
        }
        let certificate_der = certificates[0].to_vec();
        let (remaining, parsed) = x509_parser::parse_x509_certificate(&certificate_der)
            .map_err(|_| IdentityError::Invalid)?;
        if !remaining.is_empty()
            || parsed.public_key().raw != key.subject_public_key_info()
            || parsed.issuer() != parsed.subject()
            || !parsed
                .basic_constraints()
                .map_err(|_| IdentityError::Invalid)?
                .is_some_and(|extension| extension.value.ca)
            || !parsed
                .key_usage()
                .map_err(|_| IdentityError::Invalid)?
                .is_some_and(|extension| extension.value.key_cert_sign())
        {
            return Err(IdentityError::Invalid);
        }
        parsed
            .verify_signature(None)
            .map_err(|_| IdentityError::Unauthorized)?;
        ensure_validity(&parsed, now)?;
        let certificate_pem = certificate_pem(&certificate_der);
        let issuer = Issuer::from_ca_cert_der(&CertificateDer::from(certificate_der.clone()), key)
            .map_err(|_| IdentityError::Invalid)?;
        Ok(Self {
            issuer,
            certificate_der,
            certificate_pem,
            _lock: lock,
        })
    }

    pub fn ca_certificate_pem(&self) -> &str {
        &self.certificate_pem
    }
    pub fn ca_certificate_der(&self) -> &[u8] {
        &self.certificate_der
    }

    pub(super) fn ensure_current(&self, now: u64) -> Result<u64, IdentityError> {
        let (_, certificate) = x509_parser::parse_x509_certificate(&self.certificate_der)
            .map_err(|_| IdentityError::Invalid)?;
        ensure_validity(&certificate, now)?;
        u64::try_from(certificate.validity().not_after.timestamp())
            .map_err(|_| IdentityError::Invalid)
    }
}

pub(super) fn timestamp(value: u64) -> Result<OffsetDateTime, IdentityError> {
    OffsetDateTime::from_unix_timestamp(i64::try_from(value).map_err(|_| IdentityError::Invalid)?)
        .map_err(|_| IdentityError::Invalid)
}

pub(super) fn ensure_validity(
    certificate: &x509_parser::certificate::X509Certificate<'_>,
    now: u64,
) -> Result<(), IdentityError> {
    let now = i64::try_from(now).map_err(|_| IdentityError::Invalid)?;
    if now < certificate.validity().not_before.timestamp()
        || now >= certificate.validity().not_after.timestamp()
    {
        return Err(IdentityError::Expired);
    }
    Ok(())
}

fn certificate_pem(der: &[u8]) -> String {
    let encoded = STANDARD.encode(der);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    for chunk in encoded.as_bytes().chunks(64) {
        pem.push_str(std::str::from_utf8(chunk).expect("base64 is ASCII"));
        pem.push('\n');
    }
    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}
