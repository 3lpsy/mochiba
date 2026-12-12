use base64::{Engine as _, engine::general_purpose::STANDARD};

use crate::EnsureValid;
use crate::attachment::{
    MAX_ATTACHMENT_FILE_BYTES, MAX_FILESYSTEM_CHUNK_BYTES, MAX_WORKSPACE_UPLOAD_BYTES,
    is_valid_sha256_hex, is_valid_staged_attachment_path,
};
use crate::validation::ValidationBuilder;

use super::model::FilesystemOperation;

pub(super) fn validate_transfer_operation(
    validation: &mut ValidationBuilder,
    path: &str,
    operation: &FilesystemOperation,
) {
    match operation {
        FilesystemOperation::BeginUpload {
            upload_id,
            total_size,
            expected_sha256,
            expected_version,
        } => {
            validation.merge(upload_id.ensure_valid(), "upload_id");
            validation.require(
                !path.is_empty(),
                "path",
                "invalid_upload",
                "upload requires a target path",
            );
            validation.require(
                *total_size <= MAX_WORKSPACE_UPLOAD_BYTES,
                "total_size",
                "too_large",
                "upload exceeds 50 MiB limit",
            );
            validation.require(
                is_valid_sha256_hex(expected_sha256),
                "expected_sha256",
                "invalid",
                "64-character lowercase SHA-256 hex digest required",
            );
            if let Some(version) = expected_version {
                validation.text(version, "expected_version", 256);
            }
        }
        FilesystemOperation::WriteChunk {
            upload_id,
            offset,
            data_base64,
            ..
        } => validate_write_chunk(validation, path, *upload_id, *offset, data_base64),
        FilesystemOperation::CommitUpload {
            upload_id,
            expected_sha256,
            ..
        } => {
            validation.merge(upload_id.ensure_valid(), "upload_id");
            validation.require(
                !path.is_empty(),
                "path",
                "invalid_upload",
                "commit upload requires a target path",
            );
            validation.require(
                is_valid_sha256_hex(expected_sha256),
                "expected_sha256",
                "invalid",
                "64-character lowercase SHA-256 hex digest required",
            );
        }
        FilesystemOperation::AbortUpload { upload_id, .. } => {
            validation.merge(upload_id.ensure_valid(), "upload_id");
            validation.require(
                !path.is_empty(),
                "path",
                "invalid_upload",
                "abort upload requires a target path",
            );
        }
        FilesystemOperation::StageAttachment {
            attachment_id,
            target_path,
            expected_size,
            expected_sha256,
        } => validate_stage_attachment(
            validation,
            path,
            *attachment_id,
            target_path,
            *expected_size,
            expected_sha256,
        ),
        _ => {}
    }
}

fn validate_write_chunk(
    validation: &mut ValidationBuilder,
    path: &str,
    upload_id: crate::RequestId,
    offset: u64,
    data_base64: &str,
) {
    validation.merge(upload_id.ensure_valid(), "upload_id");
    validation.require(
        !path.is_empty(),
        "path",
        "invalid_upload",
        "write chunk requires a target path",
    );
    let max_encoded = (MAX_FILESYSTEM_CHUNK_BYTES as usize).div_ceil(3) * 4;
    let decoded_len = if data_base64.len() <= max_encoded {
        STANDARD.decode(data_base64).ok().map(|b| b.len())
    } else {
        None
    };
    let is_valid = decoded_len.is_some_and(|len| {
        len > 0
            && len <= MAX_FILESYSTEM_CHUNK_BYTES as usize
            && offset
                .checked_add(len as u64)
                .is_some_and(|end| end <= MAX_WORKSPACE_UPLOAD_BYTES)
    });
    validation.require(
        is_valid,
        "data_base64",
        "invalid_chunk",
        "bounded base64 chunk within upload limits required",
    );
}

fn validate_stage_attachment(
    validation: &mut ValidationBuilder,
    path: &str,
    attachment_id: crate::RequestId,
    target_path: &str,
    expected_size: u64,
    expected_sha256: &str,
) {
    validation.merge(attachment_id.ensure_valid(), "attachment_id");
    validation.require(
        is_valid_staged_attachment_path(target_path) && (path.is_empty() || path == target_path),
        "target_path",
        "invalid_path",
        "stage target must be .mochiba-attachments/<safe_filename>",
    );
    validation.require(
        expected_size > 0 && expected_size <= MAX_ATTACHMENT_FILE_BYTES,
        "expected_size",
        "out_of_range",
        "staged attachment size is outside bounds",
    );
    validation.require(
        is_valid_sha256_hex(expected_sha256),
        "expected_sha256",
        "invalid",
        "64-character lowercase SHA-256 hex digest required",
    );
}
