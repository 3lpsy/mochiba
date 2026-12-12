use crate::ControlError;
use gatehouse_wire::{EnsureValid, FilesystemOperation, FilesystemRequest, FilesystemResponse};
use serde::{Deserialize, Serialize};

pub const MAX_FILESYSTEM_TRANSFER_BYTES: usize = 64 * 1024;
pub(crate) const MAX_FILESYSTEM_RECEIPT_BYTES: usize = 4 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FilesystemOutcome {
    Success { response: FilesystemResponse },
    Failed { reason: FilesystemFailure },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemFailure {
    Denied,
    Conflict,
    Unsupported,
    Unavailable,
    Indeterminate,
    Expired,
    TooLarge,
}
impl std::fmt::Display for FilesystemFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::Denied => "denied",
            Self::Conflict => "conflict",
            Self::Unsupported => "unsupported",
            Self::Unavailable => "unavailable",
            Self::Indeterminate => "indeterminate",
            Self::Expired => "expired",
            Self::TooLarge => "too large",
        })
    }
}
impl FilesystemOutcome {
    pub fn ensure_valid(&self) -> Result<(), ControlError> {
        if serde_json::to_vec(self)
            .map_err(|_| ControlError::Invalid)?
            .len()
            > 512 * 1024
        {
            return Err(ControlError::Invalid);
        }
        if let Self::Success {
            response: FilesystemResponse::Read { bytes, .. },
        } = self
            && bytes.len() > MAX_FILESYSTEM_TRANSFER_BYTES
        {
            return Err(ControlError::Invalid);
        }
        if let Self::Success {
            response: FilesystemResponse::ReadChunk { data_base64, .. },
        } = self
            && data_base64.len()
                > (gatehouse_wire::MAX_FILESYSTEM_CHUNK_BYTES as usize).div_ceil(3) * 4
        {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
    pub fn ensure_matches(&self, request: &FilesystemRequest) -> Result<(), ControlError> {
        self.ensure_valid()?;
        let Self::Success { response } = self else {
            return Ok(());
        };
        let matches = match (&request.operation, response) {
            (FilesystemOperation::Git { operation }, FilesystemResponse::Git { result }) => {
                git_matches(operation, result)
            }
            (
                FilesystemOperation::Changes,
                FilesystemResponse::ChangedFiles { files, branch, .. },
            ) => files.len() <= 256 && branch.as_deref().is_none_or(gatehouse_wire::is_git_ref),
            (FilesystemOperation::Diff { .. }, FilesystemResponse::Diff { patch, .. }) => {
                patch.len() <= MAX_FILESYSTEM_TRANSFER_BYTES
            }
            (
                FilesystemOperation::RestoreWorkspace { .. }
                | FilesystemOperation::RestoreWorkspaceArchive { .. },
                FilesystemResponse::RestoredWorkspace,
            )
            | (FilesystemOperation::Capabilities, FilesystemResponse::Capabilities { .. })
            | (FilesystemOperation::Stat, FilesystemResponse::Stat { .. })
            | (FilesystemOperation::Create { .. }, FilesystemResponse::Created { .. })
            | (FilesystemOperation::Write { .. }, FilesystemResponse::Written { .. })
            | (FilesystemOperation::Mkdir, FilesystemResponse::DirectoryCreated { .. })
            | (FilesystemOperation::Rename { .. }, FilesystemResponse::Renamed { .. })
            | (FilesystemOperation::Delete { .. }, FilesystemResponse::Deleted) => true,
            (FilesystemOperation::List { limit, .. }, FilesystemResponse::List { entries, .. }) => {
                entries.len() <= usize::from(*limit)
            }
            (FilesystemOperation::Read { length, .. }, FilesystemResponse::Read { bytes, .. }) => {
                bytes.len() <= *length as usize
            }
            (
                FilesystemOperation::BeginUpload { upload_id, .. },
                FilesystemResponse::UploadStarted {
                    upload_id: actual, ..
                },
            )
            | (
                FilesystemOperation::WriteChunk { upload_id, .. },
                FilesystemResponse::ChunkWritten {
                    upload_id: actual, ..
                },
            )
            | (
                FilesystemOperation::AbortUpload { upload_id, .. },
                FilesystemResponse::UploadAborted { upload_id: actual },
            ) => upload_id == actual,
            (
                FilesystemOperation::CommitUpload {
                    expected_sha256, ..
                },
                FilesystemResponse::UploadCommitted { sha256, .. },
            ) => expected_sha256 == sha256,
            (
                FilesystemOperation::ReadChunk { length, .. },
                FilesystemResponse::ReadChunk { data_base64, .. },
            ) => data_base64.len() <= (*length as usize).div_ceil(3) * 4,
            (
                FilesystemOperation::StageAttachment {
                    target_path,
                    expected_sha256,
                    ..
                },
                FilesystemResponse::AttachmentStaged { path, sha256, .. },
            ) => path == target_path && sha256 == expected_sha256,
            _ => false,
        };
        if !matches {
            return Err(ControlError::Invalid);
        }
        Ok(())
    }
    pub fn is_success(&self) -> bool {
        matches!(self, Self::Success { .. })
    }
}
pub fn ensure_filesystem_request(request: &FilesystemRequest) -> Result<(), ControlError> {
    request.ensure_valid().map_err(|_| ControlError::Invalid)?;
    if request.root_id != "workspace" {
        return Err(ControlError::Invalid);
    }
    match &request.operation {
        FilesystemOperation::Read { length, .. }
            if *length as usize > MAX_FILESYSTEM_TRANSFER_BYTES =>
        {
            Err(ControlError::Invalid)
        }
        FilesystemOperation::Create { bytes } | FilesystemOperation::Write { bytes, .. }
            if bytes.len() > MAX_FILESYSTEM_TRANSFER_BYTES =>
        {
            Err(ControlError::Invalid)
        }
        _ => Ok(()),
    }
}

fn git_matches(op: &gatehouse_wire::GitOperation, result: &gatehouse_wire::GitResult) -> bool {
    use gatehouse_wire::{GitOperation as O, GitResult as R, is_git_oid};
    match (op, result) {
        (
            O::Head,
            R::Head {
                head,
                branch,
                index,
            },
        ) => {
            is_git_oid(head)
                && is_git_oid(index)
                && branch.as_deref().is_none_or(gatehouse_wire::is_git_ref)
        }
        (O::History, R::History { commits }) => {
            commits.len() <= 100
                && commits
                    .iter()
                    .all(|c| is_git_oid(&c.id) && c.subject.len() <= 1024)
        }
        (O::Files { .. }, R::Files { paths, stats, .. }) => {
            paths.len() <= 256
                && paths.iter().all(|p| p.len() <= 4096)
                && stats.len() <= 256
                && stats
                    .iter()
                    .all(|stat| !stat.path.is_empty() && stat.path.len() <= 4096)
        }
        (O::Patch { .. }, R::Patch { patch, .. }) => patch.len() <= MAX_FILESYSTEM_TRANSFER_BYTES,
        (O::Stage | O::Unstage | O::Commit { .. }, R::Updated) => true,
        (O::Export { offset, .. }, R::Export { data, total }) => {
            *total > 0
                && *total <= 64 * 1024 * 1024
                && *offset < *total
                && !data.is_empty()
                && data.len() <= 384 * 1024
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::FilesystemOutcome;
    use gatehouse_wire::{
        ActorId, FilesystemOperation, FilesystemRequest, FilesystemResponse, GitFileStat,
        GitOperation, GitRange, GitResult, RequestId, SessionId,
    };

    fn files_request() -> FilesystemRequest {
        FilesystemRequest {
            request_id: RequestId::new(),
            actor_id: ActorId::new(),
            session_id: SessionId::new(),
            root_id: "workspace".into(),
            path: String::new(),
            operation: FilesystemOperation::Git {
                operation: GitOperation::Files {
                    range: GitRange::Branch {
                        base: "main".into(),
                    },
                },
            },
        }
    }

    #[test]
    fn git_files_outcome_accepts_empty_and_bounded_stats_and_rejects_invalid_stats() {
        let req = files_request();
        let outcome = |stats| FilesystemOutcome::Success {
            response: FilesystemResponse::Git {
                result: GitResult::Files {
                    paths: vec!["src/lib.rs".into()],
                    is_truncated: false,
                    stats,
                },
            },
        };

        outcome(Vec::new()).ensure_matches(&req).unwrap();
        outcome(vec![GitFileStat {
            path: "src/lib.rs".into(),
            added: 5,
            removed: 2,
            is_binary: false,
        }])
        .ensure_matches(&req)
        .unwrap();

        assert!(
            outcome(vec![GitFileStat {
                path: String::new(),
                added: 1,
                removed: 0,
                is_binary: false,
            }])
            .ensure_matches(&req)
            .is_err()
        );
        assert!(
            outcome(vec![GitFileStat {
                path: "a".repeat(4097),
                added: 1,
                removed: 0,
                is_binary: false,
            }])
            .ensure_matches(&req)
            .is_err()
        );
        let too_many = (0..257)
            .map(|i| GitFileStat {
                path: format!("f{i}.rs"),
                added: 1,
                removed: 0,
                is_binary: false,
            })
            .collect();
        assert!(outcome(too_many).ensure_matches(&req).is_err());
    }
}
