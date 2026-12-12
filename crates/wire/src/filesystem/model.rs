use serde::{Deserialize, Serialize};

use crate::{ActorId, RequestId, SessionId};

pub const MAX_FILESYSTEM_READ_BYTES: u32 = 1_048_576;
pub const MAX_FILESYSTEM_LIST_ENTRIES: u16 = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FilesystemPermission {
    Read,
    Create,
    Write,
    Delete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilesystemOperation {
    Git {
        operation: crate::GitOperation,
    },
    Capabilities,
    RestoreWorkspaceArchive {
        manifest: mochiba_checkpoint::ArchiveManifest,
    },
    RestoreWorkspace {
        workspace: mochiba_checkpoint::PackedWorkspace,
    },
    Changes,
    Diff {
        is_staged: bool,
    },
    Stat,
    List {
        after: Option<String>,
        limit: u16,
    },
    Read {
        offset: u64,
        length: u32,
    },
    Create {
        bytes: Vec<u8>,
    },
    Write {
        bytes: Vec<u8>,
        expected_version: String,
    },
    Mkdir,
    Rename {
        destination: String,
        expected_version: String,
    },
    Delete {
        expected_version: String,
    },
    BeginUpload {
        upload_id: RequestId,
        total_size: u64,
        expected_sha256: String,
        #[serde(default)]
        expected_version: Option<String>,
    },
    WriteChunk {
        upload_id: RequestId,
        offset: u64,
        is_overwrite: bool,
        data_base64: String,
    },
    CommitUpload {
        upload_id: RequestId,
        is_overwrite: bool,
        expected_sha256: String,
    },
    AbortUpload {
        upload_id: RequestId,
        is_overwrite: bool,
    },
    ReadChunk {
        offset: u64,
        length: u32,
    },
    StageAttachment {
        attachment_id: RequestId,
        target_path: String,
        expected_size: u64,
        expected_sha256: String,
    },
}

impl FilesystemOperation {
    /// The operation's fixed `kind` name, as its tag serializes; never its paths or bytes.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Git { .. } => "git",
            Self::Capabilities => "capabilities",
            Self::RestoreWorkspaceArchive { .. } => "restore_workspace_archive",
            Self::RestoreWorkspace { .. } => "restore_workspace",
            Self::Changes => "changes",
            Self::Diff { .. } => "diff",
            Self::Stat => "stat",
            Self::List { .. } => "list",
            Self::Read { .. } => "read",
            Self::Create { .. } => "create",
            Self::Write { .. } => "write",
            Self::Mkdir => "mkdir",
            Self::Rename { .. } => "rename",
            Self::Delete { .. } => "delete",
            Self::BeginUpload { .. } => "begin_upload",
            Self::WriteChunk { .. } => "write_chunk",
            Self::CommitUpload { .. } => "commit_upload",
            Self::AbortUpload { .. } => "abort_upload",
            Self::ReadChunk { .. } => "read_chunk",
            Self::StageAttachment { .. } => "stage_attachment",
        }
    }

    pub fn is_git(&self) -> bool {
        matches!(self, Self::Changes | Self::Diff { .. } | Self::Git { .. })
    }

    /// True for pure read-only browse operations allowed on retained stopped workspaces.
    pub fn is_read_only_browse(&self) -> bool {
        matches!(
            self,
            Self::Capabilities
                | Self::Stat
                | Self::List { .. }
                | Self::Read { .. }
                | Self::ReadChunk { .. }
        )
    }

    /// True for operations that mutate workspace entries on disk.
    pub fn is_mutation(&self) -> bool {
        matches!(
            self,
            Self::Create { .. }
                | Self::Write { .. }
                | Self::Mkdir
                | Self::Rename { .. }
                | Self::Delete { .. }
                | Self::BeginUpload { .. }
                | Self::WriteChunk { .. }
                | Self::CommitUpload { .. }
                | Self::AbortUpload { .. }
                | Self::StageAttachment { .. }
        )
    }

    pub fn permission(&self) -> FilesystemPermission {
        match self {
            Self::Git { operation } if operation.is_write() => FilesystemPermission::Write,
            Self::Create { .. }
            | Self::Mkdir
            | Self::RestoreWorkspace { .. }
            | Self::RestoreWorkspaceArchive { .. }
            | Self::BeginUpload {
                expected_version: None,
                ..
            }
            | Self::WriteChunk {
                is_overwrite: false,
                ..
            }
            | Self::CommitUpload {
                is_overwrite: false,
                ..
            }
            | Self::AbortUpload {
                is_overwrite: false,
                ..
            }
            | Self::StageAttachment { .. } => FilesystemPermission::Create,
            Self::Write { .. }
            | Self::Rename { .. }
            | Self::BeginUpload {
                expected_version: Some(_),
                ..
            }
            | Self::WriteChunk {
                is_overwrite: true, ..
            }
            | Self::CommitUpload {
                is_overwrite: true, ..
            }
            | Self::AbortUpload {
                is_overwrite: true, ..
            } => FilesystemPermission::Write,
            Self::Delete { .. } => FilesystemPermission::Delete,
            _ => FilesystemPermission::Read,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilesystemRequest {
    pub request_id: RequestId,
    pub actor_id: ActorId,
    pub session_id: SessionId,
    pub root_id: String,
    /// Empty means the authorized root itself.
    pub path: String,
    pub operation: FilesystemOperation,
}

impl FilesystemRequest {
    #[must_use]
    pub fn with_operation(&self, operation: FilesystemOperation) -> Self {
        Self {
            request_id: self.request_id,
            actor_id: self.actor_id,
            session_id: self.session_id,
            root_id: self.root_id.clone(),
            path: self.path.clone(),
            operation,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FilesystemEntry {
    pub name: String,
    pub is_directory: bool,
    pub size: u64,
    /// Change detector, not a content hash or a snapshot guarantee.
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub previous_path: Option<String>,
    pub index_status: String,
    pub worktree_status: String,
}

pub use mochiba_checkpoint::is_protected_workspace_name;
