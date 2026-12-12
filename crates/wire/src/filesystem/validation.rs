use crate::attachment::MAX_FILESYSTEM_CHUNK_BYTES;
use crate::validation::ValidationBuilder;
use crate::{EnsureValid, ValidationErrors};

use super::model::{
    FilesystemOperation, FilesystemRequest, MAX_FILESYSTEM_LIST_ENTRIES, MAX_FILESYSTEM_READ_BYTES,
};
use super::transfer_validation::validate_transfer_operation;

fn validate_normal_path(validation: &mut ValidationBuilder, path: &str, field: &str) {
    validation.relative_path(path, field);
    validation.require(
        path.split('/')
            .all(|part| !part.is_empty() && part != "." && !part.contains('\\')),
        field,
        "invalid_path",
        "must use normal path components",
    );
}

fn is_path_prefix(prefix: &str, candidate: &str) -> bool {
    candidate
        .strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn validate_mutation_operation(
    validation: &mut ValidationBuilder,
    path: &str,
    operation: &FilesystemOperation,
) {
    match operation {
        FilesystemOperation::Write {
            bytes,
            expected_version,
        } => {
            validation.text(expected_version, "expected_version", 256);
            validation.require(
                !path.is_empty() && bytes.len() <= MAX_FILESYSTEM_READ_BYTES as usize,
                "bytes",
                "invalid_write",
                "write needs a filename and bounded content",
            );
        }
        FilesystemOperation::Create { bytes } => {
            validation.require(
                !path.is_empty() && bytes.len() <= MAX_FILESYSTEM_READ_BYTES as usize,
                "bytes",
                "invalid_create",
                "create needs a filename and bounded content",
            );
        }
        FilesystemOperation::Mkdir => {
            validation.require(
                !path.is_empty(),
                "path",
                "invalid_mkdir",
                "mkdir requires a directory path",
            );
        }
        FilesystemOperation::Rename {
            destination,
            expected_version,
        } => {
            validation.text(expected_version, "expected_version", 256);
            validation.require(
                !path.is_empty(),
                "path",
                "invalid_rename",
                "rename requires a source path",
            );
            validate_normal_path(validation, destination, "destination");
            validation.require(
                destination != path
                    && !is_path_prefix(path, destination)
                    && !is_path_prefix(destination, path),
                "destination",
                "invalid_rename",
                "rename destination must differ and not nest with source",
            );
        }
        FilesystemOperation::Delete { expected_version } => {
            validation.text(expected_version, "expected_version", 256);
            validation.require(
                !path.is_empty(),
                "path",
                "invalid_delete",
                "delete requires a target path",
            );
        }
        _ => validate_transfer_operation(validation, path, operation),
    }
}

impl EnsureValid for FilesystemRequest {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.request_id.ensure_valid(), "request_id");
        validation.merge(self.actor_id.ensure_valid(), "actor_id");
        validation.merge(self.session_id.ensure_valid(), "session_id");
        validation.text(&self.root_id, "root_id", 128);
        if !self.path.is_empty() {
            validate_normal_path(&mut validation, &self.path, "path");
        }
        match &self.operation {
            FilesystemOperation::Git { operation } => validation.require(
                operation.is_valid(&self.path),
                "git",
                "invalid",
                "invalid Git operation",
            ),
            FilesystemOperation::RestoreWorkspaceArchive { manifest } => validation.require(
                self.path.is_empty() && manifest.is_valid(),
                "workspace",
                "invalid",
                "restore needs a valid manifest at the workspace root",
            ),
            FilesystemOperation::RestoreWorkspace { workspace } => validation.require(
                self.path.is_empty() && workspace.is_bounded(),
                "workspace",
                "invalid",
                "restore needs a bounded archive at the workspace root",
            ),
            FilesystemOperation::Changes => validation.require(
                self.path.is_empty(),
                "path",
                "invalid_path",
                "changes require the workspace root",
            ),
            FilesystemOperation::Diff { .. } => validation.require(
                !self.path.is_empty(),
                "path",
                "invalid_path",
                "diff requires a filename",
            ),
            FilesystemOperation::List { after, limit } => {
                validation.require(
                    *limit > 0 && *limit <= MAX_FILESYSTEM_LIST_ENTRIES,
                    "limit",
                    "invalid_limit",
                    "listing limit is outside bounds",
                );
                if let Some(after) = after {
                    validation.text(after, "after", 255);
                    validation.require(
                        !after.contains('/') && !after.contains('\\'),
                        "after",
                        "invalid_cursor",
                        "cursor must be a single filename",
                    );
                }
            }
            FilesystemOperation::Read { offset, length } => {
                validation.require(
                    *length > 0
                        && *length <= MAX_FILESYSTEM_READ_BYTES
                        && offset.checked_add(u64::from(*length)).is_some(),
                    "length",
                    "invalid_range",
                    "read range is outside bounds",
                );
            }
            FilesystemOperation::ReadChunk { offset, length } => {
                validation.require(
                    !self.path.is_empty()
                        && *length > 0
                        && *length <= MAX_FILESYSTEM_CHUNK_BYTES
                        && offset.checked_add(u64::from(*length)).is_some(),
                    "length",
                    "invalid_range",
                    "read chunk needs a filename and bounded range",
                );
            }
            FilesystemOperation::Write { .. }
            | FilesystemOperation::Create { .. }
            | FilesystemOperation::Mkdir
            | FilesystemOperation::Rename { .. }
            | FilesystemOperation::Delete { .. }
            | FilesystemOperation::BeginUpload { .. }
            | FilesystemOperation::WriteChunk { .. }
            | FilesystemOperation::CommitUpload { .. }
            | FilesystemOperation::AbortUpload { .. }
            | FilesystemOperation::StageAttachment { .. } => {
                validate_mutation_operation(&mut validation, &self.path, &self.operation);
            }
            FilesystemOperation::Capabilities | FilesystemOperation::Stat => {}
        }
        validation.finish()
    }
}
