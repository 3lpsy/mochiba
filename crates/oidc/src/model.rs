use openidconnect::{Nonce, PkceCodeVerifier};
use orch_runtime::SecretString;
use std::{fmt, path::PathBuf, time::Instant};

#[derive(Debug)]
pub struct Config {
    pub issuer_url: String,
    pub client_id: String,
    pub client_secret: Option<SecretString>,
    pub redirect_url: String,
    pub ca_file: Option<PathBuf>,
}

pub struct Authorization {
    pub url: String,
    pub state: String,
    pub pending: PendingAuthorization,
}
impl fmt::Debug for Authorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Authorization([REDACTED])")
    }
}

/// Consumed once by the callback; the caller must also enforce browser-bound state.
pub struct PendingAuthorization {
    pub(crate) nonce: Nonce,
    pub(crate) verifier: PkceCodeVerifier,
    pub(crate) binding: (String, String, String),
    pub(crate) started: Instant,
}
impl fmt::Debug for PendingAuthorization {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("PendingAuthorization([REDACTED])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalIdentity {
    pub issuer: String,
    pub subject: String,
    pub verified_email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum OidcError {
    #[error("invalid OpenID Connect configuration or request: {0}")]
    Invalid(&'static str),
    #[error("OpenID Connect provider unavailable: {0}")]
    Unavailable(crate::ProviderFailure),
    #[error("OpenID Connect identity could not be verified: {0}")]
    Unauthorized(crate::Refusal),
}
impl From<crate::Refusal> for OidcError {
    fn from(refusal: crate::Refusal) -> Self {
        Self::Unauthorized(refusal)
    }
}
