use thiserror::Error;

#[derive(Debug, Error)]
pub enum SecretError {
    #[error("credential authorization denied")]
    Denied,
    #[error("credential lease expired or was revoked")]
    Expired,
    #[error("credential request is invalid")]
    Invalid,
    #[error("credential environment conflicts with launch environment")]
    EnvironmentConflict,
    #[error("credential version conflicted with a newer update")]
    Conflict,
    #[error("credential broker unavailable")]
    Unavailable,
}
