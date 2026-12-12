use serde::{Deserialize, Serialize};

use super::model::{ChangedFile, FilesystemEntry};
use crate::RequestId;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FilesystemResponse {
    Git {
        result: crate::GitResult,
    },
    RestoredWorkspace,
    ChangedFiles {
        is_repository: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        files: Vec<ChangedFile>,
        is_truncated: bool,
    },
    Diff {
        patch: String,
        is_truncated: bool,
    },
    Capabilities {
        is_read_supported: bool,
        is_create_supported: bool,
        is_overwrite_supported: bool,
        #[serde(default)]
        is_write_supported: bool,
        #[serde(default)]
        is_mkdir_supported: bool,
        #[serde(default)]
        is_rename_supported: bool,
        #[serde(default)]
        is_delete_supported: bool,
        #[serde(default)]
        is_session_stopped: bool,
        is_snapshot_supported: bool,
        #[serde(default)]
        is_chunked_upload_supported: bool,
        #[serde(default)]
        max_upload_bytes: u64,
        #[serde(default)]
        is_attachment_staging_supported: bool,
    },
    Stat {
        entry: FilesystemEntry,
    },
    List {
        entries: Vec<FilesystemEntry>,
        next: Option<String>,
    },
    Read {
        bytes: Vec<u8>,
        version: String,
        is_eof: bool,
    },
    Created {
        entry: FilesystemEntry,
    },
    Written {
        entry: FilesystemEntry,
    },
    DirectoryCreated {
        entry: FilesystemEntry,
    },
    Renamed {
        entry: FilesystemEntry,
    },
    Deleted,
    UploadStarted {
        upload_id: RequestId,
        chunk_size: u32,
        max_size: u64,
    },
    ChunkWritten {
        upload_id: RequestId,
        bytes_written: u64,
    },
    UploadCommitted {
        entry: FilesystemEntry,
        sha256: String,
    },
    UploadAborted {
        upload_id: RequestId,
    },
    ReadChunk {
        data_base64: String,
        version: String,
        total_size: u64,
        is_eof: bool,
    },
    AttachmentStaged {
        path: String,
        entry: FilesystemEntry,
        sha256: String,
    },
}
