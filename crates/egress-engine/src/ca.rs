use std::net::IpAddr;
use std::sync::Arc;

use gatehouse_wire::SessionId;
use rcgen::{
    BasicConstraints, CertificateParams, CertifiedIssuer, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls::ServerConfig;
use rustls::pki_types::PrivatePkcs8KeyDer;

use crate::EgressError;

/// Ephemeral per-session CA; the private key never leaves the trusted engine process.
pub struct SessionCaBundle {
    session_id: SessionId,
    issuer: CertifiedIssuer<'static, KeyPair>,
    public_pem: String,
}

impl SessionCaBundle {
    pub fn generate(session_id: SessionId) -> Result<Self, EgressError> {
        let mut params = CertificateParams::new(Vec::<String>::new())
            .map_err(|err| EgressError::Tls(err.to_string()))?;
        params.is_ca = IsCa::Ca(BasicConstraints::Constrained(0));
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        params.not_before = time::OffsetDateTime::now_utc() - time::Duration::minutes(5);
        params.not_after = time::OffsetDateTime::now_utc() + time::Duration::days(30);
        let key = KeyPair::generate().map_err(|err| EgressError::Tls(err.to_string()))?;
        let issuer = CertifiedIssuer::self_signed(params, key)
            .map_err(|err| EgressError::Tls(err.to_string()))?;
        let public_pem = issuer.pem();
        Ok(Self {
            session_id,
            issuer,
            public_pem,
        })
    }

    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    /// Public PEM certificate safe to install in the sandbox trust store.
    pub fn public_pem(&self) -> &str {
        &self.public_pem
    }

    pub fn issuer(&self) -> &CertifiedIssuer<'static, KeyPair> {
        &self.issuer
    }

    /// Generates a fresh per-CONNECT ECDSA P-256 leaf cert and rustls `ServerConfig` (no cache).
    pub fn leaf_server_config(&self, host: &str) -> Result<Arc<ServerConfig>, EgressError> {
        let key = KeyPair::generate().map_err(|err| EgressError::Tls(err.to_string()))?;
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::NoCa;
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        if let Ok(ip) = host.parse::<IpAddr>() {
            params.subject_alt_names = vec![SanType::IpAddress(ip)];
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, ip.to_string());
        } else {
            let lower = host.to_ascii_lowercase();
            if !crate::policy::is_canonical_hostname(&lower) {
                return Err(EgressError::Tls(format!(
                    "invalid or wildcard SAN hostname: {host}"
                )));
            }
            let ia5 = lower
                .clone()
                .try_into()
                .map_err(|err| EgressError::Tls(format!("invalid SAN hostname: {err}")))?;
            params.subject_alt_names = vec![SanType::DnsName(ia5)];
            params
                .distinguished_name
                .push(rcgen::DnType::CommonName, lower);
        }
        params.use_authority_key_identifier_extension = true;
        params.not_before = time::OffsetDateTime::now_utc() - time::Duration::minutes(5);
        params.not_after = time::OffsetDateTime::now_utc() + time::Duration::hours(1);
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        let leaf = params
            .signed_by(&key, &self.issuer)
            .map_err(|err| EgressError::Tls(err.to_string()))?;
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|err| EgressError::Tls(err.to_string()))?
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf.der().clone(), self.issuer.der().clone()],
                PrivatePkcs8KeyDer::from(key.serialize_der()).into(),
            )
            .map_err(|err| EgressError::Tls(err.to_string()))?;
        config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
        Ok(Arc::new(config))
    }
}

impl std::fmt::Debug for SessionCaBundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionCaBundle")
            .field("session_id", &self.session_id)
            .field("public_pem_len", &self.public_pem.len())
            .finish_non_exhaustive()
    }
}
