use thiserror::Error;

#[derive(Debug, Error)]
pub enum IdentityError {
    #[error("identity material is invalid")]
    Invalid,
    #[error("identity material has expired or is not yet valid")]
    Expired,
    #[error("identity signature or authority is invalid")]
    Unauthorized,
    #[error("identity store is unavailable or already locked")]
    Unavailable,
    #[error("identity store refused {0}")]
    File(#[from] mochiba_private_files::FileRefusal),
}
