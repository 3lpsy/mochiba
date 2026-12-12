#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitFailure {
    Authentication,
    TlsVerification,
    HostVerification,
    ReferenceUnavailable,
    Transport,
    InvalidRepository,
}
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("invalid Git acquisition input: {0}")]
    Invalid(&'static str),
    #[error("Git origin is not authorized for this executor")]
    OriginDenied,
    #[error("Git credential unavailable or incompatible with this repository")]
    CredentialDenied,
    #[error("Git operation {stage} failed ({reason:?}, exit {code:?})")]
    Command {
        stage: &'static str,
        reason: GitFailure,
        code: Option<i32>,
    },
    #[error("Git operation exceeded its time or storage limit")]
    Limit,
    #[error("Git snapshot does not match its approved manifest")]
    SnapshotMismatch,
    #[error("Git submodules need an explicit acquisition plan")]
    SubmodulesUnsupported,
    #[error("workspace destination already exists or cannot be published atomically")]
    DestinationConflict,
    #[error("Git workspace storage operation failed: {0}")]
    Io(#[from] std::io::Error),
}
