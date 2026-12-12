#[derive(Debug, thiserror::Error)]
pub enum NetworkError {
    #[error("network access denied")]
    Denied,
    #[error("service grant expired or revoked")]
    Expired,
    #[error("invalid network configuration: {0}")]
    Invalid(String),
    #[error("network operation timed out")]
    Timeout,
    #[error("streaming HTTP responses are unsupported")]
    StreamingUnsupported,
    #[error("network capacity exhausted")]
    Capacity,
    #[error("network prompt is no longer pending")]
    PromptNotFound,
    #[error("HTTP upstream request failed")]
    Http(#[source] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}
