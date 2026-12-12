#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    #[error("secret provider unavailable")]
    Provider,
    #[error("credential access denied")]
    Denied,
    #[error("invalid credential request: {0}")]
    Invalid(&'static str),
    #[error("credential state conflicts with the request")]
    Conflict,
    #[error("credential is unavailable")]
    Missing,
    #[error("credential lease expired or revoked")]
    Expired,
    #[error("credential encryption failed")]
    Encryption,
    #[error("vault key file refused {0}")]
    KeyFile(#[from] mochiba_private_files::FileRefusal),
    #[error("vault key does not match the fingerprint the database recorded")]
    KeyMismatch,
    #[error(transparent)]
    Store(#[from] gatehouse_store::StoreError),
    #[error("invalid stored credential data")]
    Encoding(#[from] serde_json::Error),
}
