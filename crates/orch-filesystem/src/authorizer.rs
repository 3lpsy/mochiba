use gatehouse_wire::FilesystemRequest;

use crate::FilesystemError;

/// Recheck the current session assignment and operation grant on every request.
pub trait FilesystemAuthorizer: Send + Sync {
    fn ensure_authorized(&self, request: &FilesystemRequest) -> Result<(), FilesystemError>;
}
