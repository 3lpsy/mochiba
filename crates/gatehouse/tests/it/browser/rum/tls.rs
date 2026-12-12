use super::super::model::Result;
use base64::Engine;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, PublicKeyData,
};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio_rustls::rustls::{ServerConfig, pki_types::PrivatePkcs8KeyDer};

pub struct Identity {
    pub config: Arc<ServerConfig>,
    pub spki: String,
    pub ca: Option<String>,
}

impl Identity {
    pub fn front() -> Result<Self> {
        let key = KeyPair::generate()?;
        let params = CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()])?;
        let certificate = params.self_signed(&key)?;
        let spki = base64::engine::general_purpose::STANDARD
            .encode(Sha256::digest(key.subject_public_key_info()));
        let config = configuration(vec![certificate.der().clone()], &key)?;
        Ok(Self {
            config,
            spki,
            ca: None,
        })
    }
    pub fn collector() -> Result<Self> {
        let mut params = CertificateParams::new(Vec::<String>::new())?;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        let issuer = CertifiedIssuer::self_signed(params, KeyPair::generate()?)?;
        let key = KeyPair::generate()?;
        let mut params = CertificateParams::new(vec!["localhost".into(), "127.0.0.1".into()])?;
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let certificate = params.signed_by(&key, &issuer)?;
        let spki = base64::engine::general_purpose::STANDARD
            .encode(Sha256::digest(key.subject_public_key_info()));
        let config = configuration(vec![certificate.der().clone(), issuer.der().clone()], &key)?;
        Ok(Self {
            config,
            spki,
            ca: Some(issuer.pem()),
        })
    }
}
fn configuration(
    chain: Vec<tokio_rustls::rustls::pki_types::CertificateDer<'static>>,
    key: &KeyPair,
) -> Result<Arc<ServerConfig>> {
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(chain, PrivatePkcs8KeyDer::from(key.serialize_der()).into())?;
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Ok(Arc::new(config))
}
