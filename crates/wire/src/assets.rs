use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::validation::ValidationBuilder;
use crate::{CredentialLease, CredentialPurpose, EnsureValid, SessionId, ValidationErrors};

pub const MAX_ASSET_BYTES: usize = 1_048_576;
pub const MAX_ASSET_COLLECTION_BYTES: usize = 32 * 1_048_576;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetKind {
    Instruction,
    Skill,
    Command,
    Agent,
    Plugin,
    Configuration,
    Mcp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetPlacement {
    Harness,
    Home,
    Workspace,
}

/// An immutable resolved asset. Content is split into blobs at larger scales.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResolvedAsset {
    pub kind: AssetKind,
    pub placement: AssetPlacement,
    pub target: String,
    pub sha256: String,
    pub content: Vec<u8>,
    #[serde(default)]
    pub is_approved: bool,
}

impl ResolvedAsset {
    pub fn new(
        kind: AssetKind,
        placement: AssetPlacement,
        target: impl Into<String>,
        content: Vec<u8>,
    ) -> Self {
        let sha256 = hex::encode(Sha256::digest(&content));
        Self {
            kind,
            placement,
            target: target.into(),
            sha256,
            content,
            is_approved: false,
        }
    }

    #[must_use]
    pub fn approved(mut self) -> Self {
        self.is_approved = true;
        self
    }
}

impl EnsureValid for ResolvedAsset {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.relative_path(&self.target, "target");
        validation.require(
            self.content.len() <= MAX_ASSET_BYTES,
            "content",
            "too_large",
            "asset exceeds the maximum encoded size",
        );
        ensure_sha256(&mut validation, &self.sha256, "sha256");
        let digest = hex::encode(Sha256::digest(&self.content));
        validation.require(
            digest.eq_ignore_ascii_case(&self.sha256),
            "sha256",
            "digest_mismatch",
            "does not match the asset content",
        );
        validation.require(
            self.kind != AssetKind::Plugin || self.is_approved,
            "is_approved",
            "approval_required",
            "executable plugin assets require explicit approval",
        );
        validation.finish()
    }
}

/// Compact transport descriptor for a server-verified remote asset fetched over mTLS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteAssetDescriptor {
    pub kind: AssetKind,
    pub placement: AssetPlacement,
    pub target: String,
    pub sha256: String,
    pub size_bytes: u64,
    pub source_id: String,
    pub revision: String,
    pub locator: String,
    #[serde(default)]
    pub is_approved: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<CredentialLease>,
}

impl EnsureValid for RemoteAssetDescriptor {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.relative_path(&self.target, "target");
        validation.relative_path(&self.locator, "locator");
        ensure_sha256(&mut validation, &self.sha256, "sha256");
        validation.require(
            self.size_bytes <= MAX_ASSET_BYTES as u64,
            "size_bytes",
            "too_large",
            "asset exceeds the maximum encoded size",
        );
        ensure_source_id(&mut validation, &self.source_id, "source_id");
        validation.text(&self.revision, "revision", 256);
        validation.require(
            self.kind == AssetKind::Skill || self.placement != AssetPlacement::Harness,
            "placement",
            "invalid_placement",
            "harness placement is reserved for skill assets",
        );
        validation.require(
            self.kind != AssetKind::Plugin || self.is_approved,
            "is_approved",
            "approval_required",
            "executable plugin assets require explicit approval",
        );
        if let Some(lease) = &self.credential {
            validation.merge(lease.ensure_valid(), "credential");
            validation.require(
                lease.purpose == CredentialPurpose::AssetFetch,
                "credential.purpose",
                "invalid_purpose",
                "remote asset lease must use asset_fetch purpose",
            );
            validation.require(
                lease.environment_name == "ASSET_AUTH",
                "credential.environment_name",
                "invalid_environment_name",
                "remote asset lease must bind ASSET_AUTH",
            );
            validation.require(
                lease.recipient == self.source_id,
                "credential.recipient",
                "recipient_mismatch",
                "remote asset lease recipient must match source_id",
            );
        }
        validation.finish()
    }
}

/// Request payload for fetching a pinned remote asset blob over the mTLS gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteAssetBlobQuery {
    pub session_id: SessionId,
    pub source_id: String,
    pub revision: String,
    pub locator: String,
    pub sha256: String,
}

impl EnsureValid for RemoteAssetBlobQuery {
    fn ensure_valid(&self) -> Result<(), ValidationErrors> {
        let mut validation = ValidationBuilder::default();
        validation.merge(self.session_id.ensure_valid(), "session_id");
        ensure_source_id(&mut validation, &self.source_id, "source_id");
        validation.text(&self.revision, "revision", 256);
        validation.relative_path(&self.locator, "locator");
        ensure_sha256(&mut validation, &self.sha256, "sha256");
        validation.finish()
    }
}

fn ensure_sha256(validation: &mut ValidationBuilder, value: &str, field: &str) {
    validation.require(
        value.len() == 64 && value.bytes().all(|byte| byte.is_ascii_hexdigit()),
        field,
        "invalid_digest",
        "must be a hexadecimal SHA-256 digest",
    );
}

fn ensure_source_id(validation: &mut ValidationBuilder, value: &str, field: &str) {
    validation.require(
        !value.is_empty()
            && value.len() <= 128
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')),
        field,
        "invalid_source_id",
        "must be an ASCII identifier of at most 128 bytes",
    );
}
