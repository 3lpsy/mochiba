use crate::{ProviderFailure, failure::bounded};
use openidconnect::{
    ClaimsVerificationError, RequestTokenError, StandardErrorResponse, core::CoreErrorResponseType,
};

/// Why a callback was refused. Carries identifiers and provider messages, never a code or token.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("the authorization code is empty, oversized or has control characters")]
    Code,
    #[error("the sign-in was started against another provider configuration")]
    Binding,
    #[error("the sign-in took longer than ten minutes")]
    Expired,
    #[error("token exchange failed: {0}")]
    TokenExchange(ExchangeFailure),
    #[error("the token response carried no ID token")]
    MissingIdToken,
    #[error("ID token rejected: {0}")]
    IdToken(IdTokenRejection),
    #[error("the ID token's authorized party is not this client")]
    AuthorizedParty,
    #[error("the access-token hash does not match the access token")]
    AccessTokenHash,
    #[error("the subject claim is empty, oversized or has control characters")]
    Subject,
}

impl Refusal {
    /// Stable across releases: operators search and alert on it.
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Code => "authorization_code_malformed",
            Self::Binding => "provider_binding_mismatch",
            Self::Expired => "state_expired",
            Self::TokenExchange(_) => "token_exchange_failed",
            Self::MissingIdToken => "id_token_missing",
            Self::IdToken(_) => "id_token_rejected",
            Self::AuthorizedParty => "authorized_party_mismatch",
            Self::AccessTokenHash => "access_token_hash_mismatch",
            Self::Subject => "subject_malformed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeFailure {
    #[error("the provider answered {error}{}", description.as_ref().map(|text| format!(" ({text})")).unwrap_or_default())]
    Provider {
        error: String,
        description: Option<String>,
    },
    #[error("{0}")]
    Request(ProviderFailure),
    #[error("the token response could not be parsed at {0}")]
    Parse(String),
    #[error("{0}")]
    Other(String),
}

impl ExchangeFailure {
    /// `code` is cut from the provider's text in case it echoes the request.
    pub(crate) fn new(
        error: RequestTokenError<crate::OidcError, StandardErrorResponse<CoreErrorResponseType>>,
        code: &str,
    ) -> Self {
        let clean = |text: &str| bounded(&text.replace(code, "[redacted]"));
        match error {
            RequestTokenError::ServerResponse(response) => Self::Provider {
                error: clean(response.error().as_ref()),
                description: response.error_description().map(|text| clean(text)),
            },
            RequestTokenError::Request(crate::OidcError::Unavailable(failure)) => {
                Self::Request(failure)
            }
            RequestTokenError::Request(error) => Self::Other(clean(&error.to_string())),
            // A parse message can quote the response, which may hold tokens: keep the path only.
            RequestTokenError::Parse(error, _) => Self::Parse(clean(&error.path().to_string())),
            RequestTokenError::Other(message) => Self::Other(clean(&message)),
        }
    }
}

/// The verifier's reason. The nonce is never quoted.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdTokenRejection {
    #[error("issuer: {0}")]
    Issuer(String),
    #[error("audience: {0}")]
    Audience(String),
    #[error("nonce does not match the sign-in")]
    Nonce,
    #[error("expiry: {0}")]
    Expiry(String),
    #[error("signature: {0}")]
    Signature(String),
    #[error("{0}")]
    Other(String),
}

impl From<ClaimsVerificationError> for IdTokenRejection {
    fn from(error: ClaimsVerificationError) -> Self {
        match error {
            ClaimsVerificationError::InvalidIssuer(detail) => Self::Issuer(bounded(&detail)),
            ClaimsVerificationError::InvalidAudience(detail) => Self::Audience(bounded(&detail)),
            ClaimsVerificationError::InvalidNonce(_) => Self::Nonce,
            ClaimsVerificationError::Expired(detail) => Self::Expiry(bounded(&detail)),
            ClaimsVerificationError::SignatureVerification(cause) => {
                Self::Signature(bounded(&cause.to_string()))
            }
            other => Self::Other(bounded(&other.to_string())),
        }
    }
}
