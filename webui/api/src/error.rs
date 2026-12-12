use mochiba_apiclient::ApiClientError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error("Sign in to continue.")]
    Unauthenticated,
    #[error("You do not have access to this action.")]
    Forbidden,
    #[error("This item is unavailable.")]
    NotFound,
    #[error("This item changed. Refresh before retrying.")]
    Conflict,
    #[error("Too many requests. Wait a moment and try again.")]
    RateLimited,
    #[error("This session runtime is no longer available. Open a new session.")]
    RuntimeUnavailable,
    #[error("This operation is unavailable on this runtime.")]
    Unsupported,
    #[error("Check the request and try again.")]
    Invalid,
    #[error("The server returned an invalid response.")]
    InvalidResponse,
    #[error("Cannot reach the server. Your draft has been kept.")]
    Unavailable,
    #[error("This request requires a browser.")]
    BrowserRequired,
}

impl From<ApiClientError> for ApiError {
    fn from(error: ApiClientError) -> Self {
        match error {
            ApiClientError::Unauthenticated => Self::Unauthenticated,
            ApiClientError::Forbidden => Self::Forbidden,
            ApiClientError::NotFound => Self::NotFound,
            ApiClientError::Conflict => Self::Conflict,
            ApiClientError::RuntimeUnavailable => Self::RuntimeUnavailable,
            ApiClientError::Unsupported => Self::Unsupported,
            ApiClientError::InvalidStatus(_) | ApiClientError::Request(_) => Self::Invalid,
            ApiClientError::Decode(_) => Self::InvalidResponse,
            ApiClientError::Http { status: 429 } => Self::RateLimited,
            ApiClientError::Http { .. } | ApiClientError::Transport(_) => Self::Unavailable,
            ApiClientError::BrowserRequired => Self::BrowserRequired,
        }
    }
}
