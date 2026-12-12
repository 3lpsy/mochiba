use std::collections::BTreeMap;

use gatehouse_wire::{
    AssetFetchStatus, AssetKind, AssetPlacement, AssetRefreshPolicy, CachedAssetFile, CachedSkill,
    SkillDefinition, SkillSource,
};
use serde::Serialize;

use crate::data::common::{CLOCK_EPOCH_SECS, Catalog, Document, SAMPLE_ASSET_SECRET_ID};

const INLINE_SHA256: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
const STANDARDS_SHA256: &str = "4f8a1c3d9e2b7a6054321fedcba987654f8a1c3d9e2b7a6054321fedcba98765";
const AUDIT_BUNDLE_SHA256: &str =
    "9b7e2f4a8c1d60359b7e2f4a8c1d60359b7e2f4a8c1d60359b7e2f4a8c1d6035";
const AUDIT_SKILL_SHA256: &str = "d4c3b2a109876543d4c3b2a109876543d4c3b2a109876543d4c3b2a109876543";
const AUDIT_CHECKS_SHA256: &str =
    "e5f6a7b8c9d01234e5f6a7b8c9d01234e5f6a7b8c9d01234e5f6a7b8c9d01234";
const BROKEN_CMD_SHA256: &str = "7a6b5c4d3e2f10987a6b5c4d3e2f10987a6b5c4d3e2f10987a6b5c4d3e2f1098";

/// Deterministic response matching `POST /api/v1/skills/{id}/refetch`.
#[derive(Debug, Clone, Serialize)]
pub struct RefetchSkillFixture {
    pub refreshed: bool,
    pub revision: u64,
    pub skill: CachedSkill,
}

pub fn skills_catalog(populated: bool) -> Catalog<CachedSkill> {
    if !populated {
        return Catalog {
            items: Vec::new(),
            next: None,
        };
    }
    Catalog {
        items: vec![
            inline_rust_review(),
            remote_org_standards(),
            remote_security_audit(),
            remote_broken_command(),
        ],
        next: None,
    }
}

pub fn refetch_org_standards() -> RefetchSkillFixture {
    let mut doc = remote_org_standards();
    doc.value.fetched_at = CLOCK_EPOCH_SECS;
    RefetchSkillFixture {
        refreshed: true,
        revision: doc.revision + 1,
        skill: doc.value,
    }
}

pub fn refetch_security_audit() -> RefetchSkillFixture {
    let mut doc = remote_security_audit();
    doc.value.fetched_at = CLOCK_EPOCH_SECS;
    RefetchSkillFixture {
        refreshed: true,
        revision: doc.revision + 1,
        skill: doc.value,
    }
}

fn inline_rust_review() -> Document<CachedSkill> {
    let content = "Check pedantic lints, boundary validation, and error paths.".to_owned();
    Document {
        id: "rust-review".to_owned(),
        revision: 2,
        value: CachedSkill {
            definition: SkillDefinition::new_skill(
                "rust-review",
                "Rust review checklist",
                SkillSource::Inline {
                    content: content.clone(),
                },
                true,
            ),
            content,
            is_content_truncated: false,
            file_digests: BTreeMap::new(),
            files: BTreeMap::new(),
            sha256: INLINE_SHA256.to_owned(),
            fetched_at: CLOCK_EPOCH_SECS.saturating_sub(3_600),
            last_fetch_status: AssetFetchStatus::Ok,
            resolved_revision: None,
        },
    }
}

fn remote_org_standards() -> Document<CachedSkill> {
    let content = "# Organization Coding Standards\n\nValidate inputs at boundaries and keep crates focused.\n".to_owned();
    Document {
        id: "org-coding-standards".to_owned(),
        revision: 3,
        value: CachedSkill {
            definition: SkillDefinition {
                id: "org-coding-standards".to_owned(),
                name: "Org coding standards".to_owned(),
                source: SkillSource::Url {
                    url: "https://assets.example.invalid/standards/coding-standards.md".to_owned(),
                },
                enabled: true,
                kind: AssetKind::Instruction,
                placement: AssetPlacement::Workspace,
                target: Some("CODING_STANDARDS.md".to_owned()),
                refresh_policy: AssetRefreshPolicy::Manual,
                credential_id: None,
                expected_sha256: Some(STANDARDS_SHA256.to_owned()),
                is_approved: false,
            },
            file_digests: BTreeMap::from([(
                "CODING_STANDARDS.md".to_owned(),
                CachedAssetFile {
                    sha256: STANDARDS_SHA256.to_owned(),
                    size_bytes: content.len() as u64,
                },
            )]),
            content,
            is_content_truncated: false,
            files: BTreeMap::new(),
            sha256: STANDARDS_SHA256.to_owned(),
            fetched_at: CLOCK_EPOCH_SECS.saturating_sub(1_800),
            last_fetch_status: AssetFetchStatus::Ok,
            resolved_revision: None,
        },
    }
}

fn remote_security_audit() -> Document<CachedSkill> {
    let content = "---\nname: security-audit\ndescription: Audit authz, secrets, and SSRF boundaries\n---\nVerify all boundary checks.\n".to_owned();
    Document {
        id: "security-audit-skill".to_owned(),
        revision: 2,
        value: CachedSkill {
            definition: SkillDefinition {
                id: "security-audit-skill".to_owned(),
                name: "Security audit checklist".to_owned(),
                source: SkillSource::Git {
                    repository: "https://git.example.invalid/security/skills.git".to_owned(),
                    revision: "main".to_owned(),
                    path: "skills/security-audit".to_owned(),
                },
                enabled: true,
                kind: AssetKind::Skill,
                placement: AssetPlacement::Harness,
                target: None,
                refresh_policy: AssetRefreshPolicy::OnAttach,
                credential_id: Some(SAMPLE_ASSET_SECRET_ID.to_owned()),
                expected_sha256: None,
                is_approved: false,
            },
            file_digests: BTreeMap::from([
                (
                    "SKILL.md".to_owned(),
                    CachedAssetFile {
                        sha256: AUDIT_SKILL_SHA256.to_owned(),
                        size_bytes: content.len() as u64,
                    },
                ),
                (
                    "checks/auth.md".to_owned(),
                    CachedAssetFile {
                        sha256: AUDIT_CHECKS_SHA256.to_owned(),
                        size_bytes: 428,
                    },
                ),
            ]),
            content,
            is_content_truncated: false,
            files: BTreeMap::new(),
            sha256: AUDIT_BUNDLE_SHA256.to_owned(),
            fetched_at: CLOCK_EPOCH_SECS.saturating_sub(600),
            last_fetch_status: AssetFetchStatus::Ok,
            resolved_revision: Some("a1b2c3d4e5f60718293a4b5c6d7e8f9012345678".to_owned()),
        },
    }
}

fn remote_broken_command() -> Document<CachedSkill> {
    let content = "# Release preflight\nRun cargo-check and verify container digests.\n".to_owned();
    Document {
        id: "broken-remote-cmd".to_owned(),
        revision: 4,
        value: CachedSkill {
            definition: SkillDefinition {
                id: "broken-remote-cmd".to_owned(),
                name: "Release check command".to_owned(),
                source: SkillSource::Url {
                    url: "https://assets.example.invalid/commands/release-check.md".to_owned(),
                },
                enabled: true,
                kind: AssetKind::Command,
                placement: AssetPlacement::Home,
                target: Some("commands/release-check.md".to_owned()),
                refresh_policy: AssetRefreshPolicy::Manual,
                credential_id: None,
                expected_sha256: None,
                is_approved: false,
            },
            file_digests: BTreeMap::from([(
                "commands/release-check.md".to_owned(),
                CachedAssetFile {
                    sha256: BROKEN_CMD_SHA256.to_owned(),
                    size_bytes: content.len() as u64,
                },
            )]),
            content,
            is_content_truncated: false,
            files: BTreeMap::new(),
            sha256: BROKEN_CMD_SHA256.to_owned(),
            fetched_at: CLOCK_EPOCH_SECS.saturating_sub(86_400),
            last_fetch_status: AssetFetchStatus::Failed {
                attempted_at: CLOCK_EPOCH_SECS.saturating_sub(300),
                code: "timeout".to_owned(),
                message: "Upstream asset request timed out.".to_owned(),
            },
            resolved_revision: None,
        },
    }
}
