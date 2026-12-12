use thiserror::Error;

#[derive(Debug, Error)]
pub enum FilesystemError {
    #[error("filesystem access denied")]
    Unauthorized,
    #[error(transparent)]
    Invalid(#[from] gatehouse_wire::ValidationErrors),
    #[error("filesystem object is unavailable")]
    Unavailable,
    #[error("filesystem operation is unsupported")]
    Unsupported,
    #[error("filesystem object changed or already exists")]
    Conflict,
    #[error("filesystem operation exceeded its work limit")]
    Limit,
    #[error("filesystem operation failed")]
    Io(#[source] std::io::Error),
}

impl From<std::io::Error> for FilesystemError {
    fn from(error: std::io::Error) -> Self {
        match error.raw_os_error() {
            Some(libc::ENOSYS | libc::EOPNOTSUPP) => Self::Unsupported,
            Some(libc::EEXIST | libc::ENOTEMPTY | libc::EISDIR) => Self::Conflict,
            Some(libc::ENOENT | libc::EACCES | libc::ELOOP | libc::EXDEV | libc::ENOTDIR) => {
                Self::Unavailable
            }
            _ => Self::Io(error),
        }
    }
}
