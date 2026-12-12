//! Typed filesystem records matching `mochiba-webui-api` and `gatehouse-wire` DTOs.

use gatehouse_wire::{
    ChangedFile, FilesystemEntry, FilesystemOperation, FilesystemRequest, FilesystemResponse,
    RequestId, SessionId,
};
use serde::Serialize;

use crate::data::common::{actor_id, fs_request_id};

/// Failure reasons matching `mochiba-webui-api::FilesystemFailure`.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemFailure {
    Conflict,
    Unavailable,
}

/// Immediate filesystem command outcome matching `mochiba-webui-api::FilesystemOutcome`.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum FilesystemOutcome {
    Success { response: FilesystemResponse },
    Failed { reason: FilesystemFailure },
}

/// Completed filesystem record matching `mochiba-webui-api::FilesystemRecord`.
#[derive(Debug, Clone, Serialize)]
pub struct FilesystemRecord {
    pub request: FilesystemRequest,
    pub machine_id: String,
    pub runtime_epoch: Option<RequestId>,
    pub sequence: u64,
    pub outcome: Option<FilesystemOutcome>,
}

pub fn filesystem_capabilities_record(
    session_id: SessionId,
    is_writable: bool,
) -> FilesystemRecord {
    success_record(
        session_id,
        "",
        FilesystemOperation::Capabilities,
        1,
        FilesystemResponse::Capabilities {
            is_read_supported: true,
            is_create_supported: is_writable,
            is_overwrite_supported: is_writable,
            is_write_supported: is_writable,
            is_mkdir_supported: is_writable,
            is_rename_supported: is_writable,
            is_delete_supported: is_writable,
            is_session_stopped: false,
            is_snapshot_supported: true,
            is_chunked_upload_supported: is_writable,
            max_upload_bytes: if is_writable {
                gatehouse_wire::MAX_WORKSPACE_UPLOAD_BYTES
            } else {
                0
            },
            is_attachment_staging_supported: is_writable,
        },
    )
}

pub fn filesystem_changes_record(session_id: SessionId, has_changes: bool) -> FilesystemRecord {
    let (branch, files) = if has_changes {
        (
            "feat-api-transport",
            vec![
                changed_file("crates/apiclient/src/client.rs", None, "M", " "),
                changed_file("webui/app/src/auth.rs", None, " ", "M"),
                changed_file("docs/architecture.md", None, "?", "?"),
            ],
        )
    } else {
        ("main", Vec::new())
    };
    success_record(
        session_id,
        "",
        FilesystemOperation::Changes,
        2,
        FilesystemResponse::ChangedFiles {
            is_repository: true,
            branch: Some(branch.to_owned()),
            files,
            is_truncated: false,
        },
    )
}

pub fn filesystem_diff_record(
    session_id: SessionId,
    path: &str,
    is_staged: bool,
    unified_diff: &str,
) -> FilesystemRecord {
    success_record(
        session_id,
        path,
        FilesystemOperation::Diff { is_staged },
        3,
        FilesystemResponse::Diff {
            patch: unified_diff.to_owned(),
            is_truncated: false,
        },
    )
}

pub fn filesystem_list_record(
    session_id: SessionId,
    path: &str,
    sequence: u64,
    entries: Vec<FilesystemEntry>,
) -> FilesystemRecord {
    success_record(
        session_id,
        path,
        FilesystemOperation::List {
            after: None,
            limit: 256,
        },
        sequence,
        FilesystemResponse::List {
            entries,
            next: None,
        },
    )
}

pub fn filesystem_read_record(
    session_id: SessionId,
    path: &str,
    content: &str,
    version: &str,
) -> FilesystemRecord {
    success_record(
        session_id,
        path,
        FilesystemOperation::Read {
            offset: 0,
            length: 65_536,
        },
        9,
        FilesystemResponse::Read {
            bytes: content.as_bytes().to_vec(),
            version: version.to_owned(),
            is_eof: true,
        },
    )
}

pub fn filesystem_unavailable_record(session_id: SessionId) -> FilesystemRecord {
    failed_record(
        session_id,
        "",
        FilesystemOperation::Capabilities,
        FilesystemFailure::Unavailable,
    )
}

pub fn failed_record(
    session_id: SessionId,
    path: &str,
    operation: FilesystemOperation,
    reason: FilesystemFailure,
) -> FilesystemRecord {
    FilesystemRecord {
        request: make_request(session_id, path, operation),
        machine_id: "worker-alpha".to_owned(),
        runtime_epoch: None,
        sequence: 1,
        outcome: Some(FilesystemOutcome::Failed { reason }),
    }
}

pub fn dir_entry(name: &str) -> FilesystemEntry {
    FilesystemEntry {
        name: name.to_owned(),
        is_directory: true,
        size: 0,
        version: "v1".to_owned(),
    }
}

pub fn file_entry(name: &str, size: u64, version: &str) -> FilesystemEntry {
    FilesystemEntry {
        name: name.to_owned(),
        is_directory: false,
        size,
        version: version.to_owned(),
    }
}

pub(crate) fn changed_file(
    path: &str,
    previous_path: Option<&str>,
    index_status: &str,
    worktree_status: &str,
) -> ChangedFile {
    ChangedFile {
        path: path.to_owned(),
        previous_path: previous_path.map(str::to_owned),
        index_status: index_status.to_owned(),
        worktree_status: worktree_status.to_owned(),
    }
}

pub(crate) fn success_record(
    session_id: SessionId,
    path: &str,
    operation: FilesystemOperation,
    sequence: u64,
    response: FilesystemResponse,
) -> FilesystemRecord {
    FilesystemRecord {
        request: make_request(session_id, path, operation),
        machine_id: "worker-alpha".to_owned(),
        runtime_epoch: None,
        sequence,
        outcome: Some(FilesystemOutcome::Success { response }),
    }
}

fn make_request(
    session_id: SessionId,
    path: &str,
    operation: FilesystemOperation,
) -> FilesystemRequest {
    FilesystemRequest {
        request_id: fs_request_id(),
        actor_id: actor_id(),
        session_id,
        root_id: "workspace".to_owned(),
        path: path.to_owned(),
        operation,
    }
}
