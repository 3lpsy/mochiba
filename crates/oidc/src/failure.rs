use crate::OidcError;
use openidconnect::DiscoveryError;

const MAX_DETAIL: usize = 256;

/// Why the provider could not be reached or understood; safe to log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProviderFailure {
    #[error("request failed: {0}")]
    Request(String),
    #[error("the provider answered with a redirect")]
    Redirect,
    #[error("the response exceeds the size limit")]
    TooLarge,
    #[error("the provider answered HTTP {0}")]
    Status(u16),
    #[error("the response could not be parsed at {0}")]
    Parse(String),
    #[error("the provider metadata is invalid: {0}")]
    Metadata(String),
}

impl ProviderFailure {
    /// reqwest puts the cause in the source chain and the URL in its own message.
    pub(crate) fn request(error: reqwest::Error) -> Self {
        let error = error.without_url();
        let mut message = error.to_string();
        let mut source = std::error::Error::source(&error);
        while let Some(cause) = source {
            message.push_str(": ");
            message.push_str(&cause.to_string());
            source = cause.source();
        }
        Self::Request(bounded(&message))
    }
}

/// Discovery and key fetches fail the same ways; response bodies are never kept.
pub(crate) fn discovery_error(error: DiscoveryError<OidcError>) -> OidcError {
    OidcError::Unavailable(match error {
        DiscoveryError::Request(error) => return error,
        DiscoveryError::Response(status, ..) => ProviderFailure::Status(status.as_u16()),
        DiscoveryError::Parse(error) => ProviderFailure::Parse(bounded(&error.path().to_string())),
        DiscoveryError::Validation(message) | DiscoveryError::Other(message) => {
            ProviderFailure::Metadata(bounded(&message))
        }
        other => ProviderFailure::Metadata(bounded(&other.to_string())),
    })
}

/// Provider-supplied text reaches the log bounded and without control characters.
pub(crate) fn bounded(value: &str) -> String {
    value
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .take(MAX_DETAIL)
        .collect()
}
