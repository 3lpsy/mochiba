#[derive(Debug, thiserror::Error)]
pub enum RelayError {
    #[error("relay access denied")]
    Denied,
    #[error("relay configuration is invalid: {0}")]
    Invalid(&'static str),
    #[error("relay grant expired")]
    Expired,
    #[error("relay grant revoked")]
    Revoked,
    #[error("relay capacity exhausted")]
    Capacity,
    #[error("relay byte limit exceeded")]
    ByteLimit,
    #[error("relay idle deadline exceeded")]
    Idle,
    #[error("relay write deadline exceeded")]
    WriteTimeout,
    #[error("relay I/O failed")]
    Io(#[source] std::io::Error),
}
