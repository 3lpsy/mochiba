use crate::{ControlError, ServerMessage};
use gatehouse_wire::FilesystemOperation;
use sha2::{Digest, Sha256};

pub(super) fn wire_fingerprint(message: &ServerMessage) -> Result<[u8; 32], ControlError> {
    let bytes = serde_json::to_vec(message).map_err(|_| ControlError::Invalid)?;
    Ok(Sha256::digest(bytes).into())
}

// Replayed restores keep the same identity when a revoked grant withholds their file bytes.
pub(super) fn assignment_fingerprint(message: &ServerMessage) -> Result<[u8; 32], ControlError> {
    if let ServerMessage::Filesystem {
        sequence,
        expires_at_unix_seconds,
        request,
        traceparent,
    } = message
        && let FilesystemOperation::RestoreWorkspace { workspace } = &request.operation
    {
        let reference = request.with_operation(FilesystemOperation::RestoreWorkspaceArchive {
            manifest: workspace.manifest(),
        });
        return wire_fingerprint(&ServerMessage::Filesystem {
            sequence: *sequence,
            expires_at_unix_seconds: *expires_at_unix_seconds,
            request: reference,
            traceparent: traceparent.clone(),
        });
    }
    wire_fingerprint(message)
}

#[cfg(test)]
mod tests;
