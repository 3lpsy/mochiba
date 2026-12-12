use serde::{Deserialize, Serialize};

use crate::validation::ValidationBuilder;
use crate::{EnsureValid, RequestId, SessionId, ValidationErrors};

pub const MAX_MESSAGE_ATTACHMENTS: usize = 100;
pub const MAX_INLINE_PROVIDER_IMAGES: usize = 4;
pub const MAX_ATTACHMENT_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_ATTACHMENT_FILE_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_ATTACHMENT_PREVIEW_BYTES: usize = 160 * 1024;
pub const MAX_INLINE_TEXT_PASTE_BYTES: usize = 32 * 1024;
pub const MAX_FILESYSTEM_CHUNK_BYTES: u32 = 256 * 1024;
pub const MAX_WORKSPACE_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
pub const MAX_ATTACHMENT_IMAGE_DIMENSION: u32 = 8_192;
pub const STAGED_ATTACHMENTS_DIR: &str = ".mochiba-attachments";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    Image,
    Svg,
    Pdf,
    Audio,
    Video,
    Markdown,
    Html,
    Json,
    Csv,
    Code,
    Text,
    Archive,
    Binary,
}

impl AttachmentKind {
    /// Maximum allowed byte size for this attachment category.
    pub const fn max_bytes(self) -> u64 {
        match self {
            Self::Image => MAX_ATTACHMENT_IMAGE_BYTES,
            _ => MAX_ATTACHMENT_FILE_BYTES,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAttachment {
    pub attachment_id: RequestId,
    pub session_id: SessionId,
    pub filename: String,
    pub media_type: String,
    pub kind: AttachmentKind,
    pub byte_size: u64,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default)]
    pub has_preview: bool,
    pub created_at_unix_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageAttachment {
    pub attachment_id: RequestId,
    pub filename: String,
    pub media_type: String,
    pub kind: AttachmentKind,
    pub byte_size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged_path: Option<String>,
}

/// True when `value` is a 64-character lowercase hexadecimal SHA-256 digest.
pub fn is_valid_sha256_hex(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// True when `name` is a single safe UTF-8 filename without path separators or control chars.
pub fn is_valid_attachment_filename(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '\0'])
        && !name.chars().any(char::is_control)
}

/// True when `path` targets a single non-protected file directly under `.mochiba-attachments/`.
pub fn is_valid_staged_attachment_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(".mochiba-attachments/") else {
        return false;
    };
    is_valid_attachment_filename(rest) && !crate::is_protected_workspace_name(rest)
}

/// True when `media_type` is a bounded ASCII `type/subtype` MIME identifier.
pub fn is_valid_media_type(media_type: &str) -> bool {
    if media_type.is_empty() || media_type.len() > 128 {
        return false;
    }
    let Some((major, minor)) = media_type.split_once('/') else {
        return false;
    };
    is_mime_token(major) && is_mime_token(minor)
}

fn is_mime_token(part: &str) -> bool {
    !part.is_empty()
        && part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'+' | b'.' | b'_'))
}

fn validate_dimensions(
    validation: &mut ValidationBuilder,
    width: Option<u32>,
    height: Option<u32>,
) {
    validation.require(
        width.is_some() == height.is_some(),
        "dimensions",
        "invalid",
        "width and height must both be present or both omitted",
    );
    if let (Some(w), Some(h)) = (width, height) {
        validation.require(
            (1..=MAX_ATTACHMENT_IMAGE_DIMENSION).contains(&w)
                && (1..=MAX_ATTACHMENT_IMAGE_DIMENSION).contains(&h),
            "dimensions",
            "out_of_range",
            "image dimensions exceed supported bounds",
        );
    }
}

impl EnsureValid for SessionAttachment {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.merge(self.attachment_id.ensure_valid(), "attachment_id");
        v.merge(self.session_id.ensure_valid(), "session_id");
        v.require(
            is_valid_attachment_filename(&self.filename),
            "filename",
            "invalid",
            "single safe UTF-8 filename required",
        );
        v.require(
            is_valid_media_type(&self.media_type),
            "media_type",
            "invalid",
            "valid MIME type required",
        );
        v.require(
            self.byte_size > 0 && self.byte_size <= self.kind.max_bytes(),
            "byte_size",
            "out_of_range",
            "attachment size is outside allowed bounds",
        );
        v.require(
            is_valid_sha256_hex(&self.sha256),
            "sha256",
            "invalid",
            "64-character lowercase SHA-256 hex digest required",
        );
        validate_dimensions(&mut v, self.width, self.height);
        v.finish()
    }
}

impl EnsureValid for MessageAttachment {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut v = ValidationBuilder::default();
        v.merge(self.attachment_id.ensure_valid(), "attachment_id");
        v.require(
            is_valid_attachment_filename(&self.filename),
            "filename",
            "invalid",
            "single safe UTF-8 filename required",
        );
        v.require(
            is_valid_media_type(&self.media_type),
            "media_type",
            "invalid",
            "valid MIME type required",
        );
        v.require(
            self.byte_size > 0 && self.byte_size <= self.kind.max_bytes(),
            "byte_size",
            "out_of_range",
            "attachment size is outside allowed bounds",
        );
        validate_dimensions(&mut v, self.width, self.height);
        if let Some(staged) = &self.staged_path {
            v.require(
                is_valid_staged_attachment_path(staged),
                "staged_path",
                "invalid",
                "staged path must target .mochiba-attachments/<filename>",
            );
        }
        v.finish()
    }
}
