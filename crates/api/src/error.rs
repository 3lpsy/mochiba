#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("{0}")]
    Invalid(&'static str),
    #[error("could not reach Gatehouse: {0}")]
    Transport(reqwest::Error),
    #[error("Gatehouse returned HTTP {status}: {reason}")]
    Http { status: u16, reason: &'static str },
    #[error("could not access local CLI file: {0}")]
    Io(#[from] std::io::Error),
    #[error("Gatehouse returned invalid JSON")]
    Json(#[from] serde_json::Error),
}
