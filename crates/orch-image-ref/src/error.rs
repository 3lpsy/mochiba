use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum ImageReferenceError {
    #[error("image name is outside the supported syntax")]
    InvalidName,
    #[error("image must contain exactly one sha256 digest")]
    MissingDigest,
    #[error("sha256 digest must contain 64 lowercase hexadecimal characters")]
    InvalidDigest,
}
