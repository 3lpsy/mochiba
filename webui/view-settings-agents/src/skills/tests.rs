use std::collections::BTreeMap;

use gatehouse_webui_api::{CredentialMetadata, CredentialRecord, Delivery, Document};
use gatehouse_wire::{
    AssetFetchStatus, AssetKind, AssetPlacement, AssetRefreshPolicy, CachedAssetFile, CachedSkill,
    CredentialOwner, CredentialPurpose, SkillDefinition, SkillSource,
};

use super::draft::SkillDraft;
use super::status::{
    asset_fetch_recipients, asset_kind_tag, cached_file_count, destination_label,
    fetch_status_detail, fetch_status_summary, format_bytes, format_timestamp_utc, short_sha256,
    total_cached_bytes,
};
use super::validate::slugify_asset_id;

fn asset_credential(id: &str, label: &str, recipient: &str, active: bool) -> CredentialRecord {
    CredentialRecord {
        source: Some("local".to_owned()),
        revision: 1,
        version: 1,
        metadata: CredentialMetadata {
            git: None,
            ai: None,
            id: id.to_owned(),
            label: label.to_owned(),
            owner: CredentialOwner::Server,
            is_active: active,
            allowed_profiles: vec![],
            allowed_harnesses: vec![],
            allowed_environment_names: vec!["ASSET_AUTH".to_owned()],
            allowed_deliveries: vec![Delivery {
                purpose: CredentialPurpose::AssetFetch,
                recipient: recipient.to_owned(),
            }],
        },
    }
}

#[test]
fn draft_auto_slugs_asset_id_and_aligns_with_selected_credential_recipient() {
    let creds = vec![asset_credential(
        "asset-forge-token",
        "Forge asset token",
        "security-audit-skill",
        true,
    )];
    let mut draft = SkillDraft {
        source_kind: "url".into(),
        url: "https://assets.example.invalid/standards.md".into(),
        ..SkillDraft::default()
    };
    draft.set_name("Org Coding Standards".into());
    assert_eq!(draft.id, "org-coding-standards");

    draft.set_credential("asset-forge-token".into(), &creds);
    assert_eq!(draft.id, "security-audit-skill");
    assert!(draft.credential_mismatch(&creds).is_none());

    draft.set_id("different-id".into());
    assert!(draft.credential_mismatch(&creds).is_some());
    assert!(draft.build_definition(&creds).is_err());

    draft.set_id("security-audit-skill".into());
    let def = draft.build_definition(&creds).expect("matching definition");
    assert_eq!(def.id, "security-audit-skill");
    assert_eq!(def.credential_id.as_deref(), Some("asset-forge-token"));
}

#[test]
fn draft_validates_kind_placement_target_and_plugin_rules() {
    let mut draft = SkillDraft::default();
    draft.set_name("Lint Plugin".into());
    draft.set_asset_kind(AssetKind::Plugin);
    assert_eq!(draft.placement, AssetPlacement::Home);
    draft.source_kind = "url".into();
    draft.url = "https://assets.example.invalid/lint.js".into();
    draft.target = "plugins/lint.js".into();
    draft.refresh_policy = AssetRefreshPolicy::OnAttach;

    // Unapproved plugin fails closed.
    assert!(draft.build_definition(&[]).is_err());

    // Approved on_attach remote plugin without expected_sha256 fails closed.
    draft.is_approved = true;
    assert!(draft.is_sha256_required());
    assert!(draft.build_definition(&[]).is_err());

    // Invalid SHA-256 fails closed.
    draft.expected_sha256 = "not-a-digest".into();
    assert!(draft.build_definition(&[]).is_err());

    // Valid 64-hex pin succeeds and normalizes lowercase.
    draft.expected_sha256 = "A".repeat(64);
    let def = draft.build_definition(&[]).expect("valid pinned plugin");
    assert_eq!(def.kind, AssetKind::Plugin);
    assert_eq!(def.placement, AssetPlacement::Home);
    assert_eq!(def.target.as_deref(), Some("plugins/lint.js"));
    assert_eq!(def.refresh_policy, AssetRefreshPolicy::OnAttach);
    assert_eq!(
        def.expected_sha256.as_deref(),
        Some("a".repeat(64).as_str())
    );
    assert!(def.is_approved);

    // Non-skill kind rejects traversal paths.
    draft.target = "../escape.js".into();
    assert!(draft.build_definition(&[]).is_err());
}

#[test]
fn draft_round_trips_remote_archive_and_oci_records() {
    let record = Document {
        id: "org-coding-standards".to_owned(),
        revision: 3,
        value: CachedSkill {
            definition: SkillDefinition {
                id: "org-coding-standards".to_owned(),
                name: "Org coding standards".to_owned(),
                source: SkillSource::Archive {
                    url: "https://assets.example.invalid/standards.tar.gz".to_owned(),
                    path: "docs/standards.md".to_owned(),
                },
                enabled: true,
                kind: AssetKind::Instruction,
                placement: AssetPlacement::Workspace,
                target: Some("CODING_STANDARDS.md".to_owned()),
                refresh_policy: AssetRefreshPolicy::OnAttach,
                credential_id: Some("asset-forge-token".to_owned()),
                expected_sha256: Some("b".repeat(64)),
                is_approved: false,
            },
            content: "# Standards".to_owned(),
            is_content_truncated: false,
            file_digests: BTreeMap::from([(
                "CODING_STANDARDS.md".to_owned(),
                CachedAssetFile {
                    sha256: "b".repeat(64),
                    size_bytes: 11,
                },
            )]),
            files: BTreeMap::new(),
            sha256: "b".repeat(64),
            fetched_at: 1_781_533_800,
            last_fetch_status: AssetFetchStatus::Ok,
            resolved_revision: None,
        },
    };
    let creds = vec![asset_credential(
        "asset-forge-token",
        "Forge asset token",
        "org-coding-standards",
        true,
    )];
    let mut draft = SkillDraft::from_record(&record);
    assert!(draft.is_editing());
    assert_eq!(draft.source_kind, "archive");
    assert_eq!(draft.asset_kind, AssetKind::Instruction);
    assert_eq!(draft.placement, AssetPlacement::Workspace);
    assert_eq!(draft.target, "CODING_STANDARDS.md");
    assert_eq!(draft.refresh_policy, AssetRefreshPolicy::OnAttach);

    // Editing cannot mutate Asset ID.
    draft.set_id("mutated".into());
    assert_eq!(draft.id, "org-coding-standards");

    let rebuilt = draft.build_definition(&creds).expect("rebuilt definition");
    assert_eq!(rebuilt, record.value.definition);
}

#[test]
fn status_helpers_format_timestamps_digests_and_metadata_deterministically() {
    assert_eq!(format_timestamp_utc(0), "Never");
    assert_eq!(format_timestamp_utc(1_781_533_800), "2026-06-15 14:30 UTC");
    assert_eq!(short_sha256("0123456789abcdef0123"), "0123456789ab");
    assert_eq!(short_sha256("abc"), "abc");
    assert_eq!(format_bytes(512), "512 B");
    assert_eq!(format_bytes(2_560), "2.5 KiB");
    assert_eq!(asset_kind_tag(AssetKind::Configuration), "Config");
    assert_eq!(asset_kind_tag(AssetKind::Mcp), "MCP");
    assert_eq!(slugify_asset_id("  Rust Review / v2! "), "rust-review-v2");

    let (ok, label) = fetch_status_summary(&AssetFetchStatus::Ok);
    assert!(ok);
    assert_eq!(label, "Verified");

    let failed = AssetFetchStatus::Failed {
        attempted_at: 1_781_533_800,
        code: "timeout".to_owned(),
        message: "Upstream timed out.".to_owned(),
    };
    let (ok, label) = fetch_status_summary(&failed);
    assert!(!ok);
    assert_eq!(label, "Failed: timeout");
    assert_eq!(
        fetch_status_detail(&failed),
        "Failed (timeout) at 2026-06-15 14:30 UTC: Upstream timed out."
    );

    let skill = CachedSkill {
        definition: SkillDefinition {
            id: "bundle".to_owned(),
            name: "Bundle".to_owned(),
            source: SkillSource::Oci {
                reference: "registry.example.invalid/org/bundle@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_owned(),
                path: String::new(),
            },
            enabled: true,
            kind: AssetKind::Command,
            placement: AssetPlacement::Home,
            target: Some("commands/check.md".to_owned()),
            refresh_policy: AssetRefreshPolicy::Manual,
            credential_id: None,
            expected_sha256: None,
            is_approved: false,
        },
        content: String::new(),
        is_content_truncated: false,
        file_digests: BTreeMap::from([
            (
                "commands/a.md".to_owned(),
                CachedAssetFile {
                    sha256: "a".repeat(64),
                    size_bytes: 120,
                },
            ),
            (
                "commands/b.md".to_owned(),
                CachedAssetFile {
                    sha256: "b".repeat(64),
                    size_bytes: 380,
                },
            ),
        ]),
        files: BTreeMap::new(),
        sha256: "c".repeat(64),
        fetched_at: 1_781_533_800,
        last_fetch_status: AssetFetchStatus::Ok,
        resolved_revision: None,
    };
    assert_eq!(cached_file_count(&skill), 2);
    assert_eq!(total_cached_bytes(&skill), 500);
    assert_eq!(
        destination_label(&skill.definition),
        "Harness home: commands/check.md"
    );

    let cred = asset_credential("c1", "Token", "bundle", true);
    assert_eq!(asset_fetch_recipients(&cred), vec!["bundle"]);
}

#[test]
fn asset_credentials_require_asset_auth_and_support_multiple_recipients() {
    // Missing ASSET_AUTH env name makes a credential ineligible.
    let mut missing_env = asset_credential("c2", "No env", "bundle", true);
    missing_env.metadata.allowed_environment_names.clear();
    assert_eq!(asset_fetch_recipients(&missing_env), Vec::<&str>::new());

    // Multi-recipient AssetFetch credential accepts both primary and secondary asset IDs.
    let mut multi = asset_credential("c3", "Shared token", "asset-one", true);
    multi.metadata.allowed_deliveries.push(Delivery {
        purpose: CredentialPurpose::AssetFetch,
        recipient: "asset-two".to_owned(),
    });
    assert_eq!(
        asset_fetch_recipients(&multi),
        vec!["asset-one", "asset-two"]
    );
    let mut draft = SkillDraft {
        id: "asset-two".into(),
        id_manually_edited: true,
        name: "Asset Two".into(),
        source_kind: "url".into(),
        url: "https://assets.example.invalid/two.md".into(),
        credential_id: "c3".into(),
        ..SkillDraft::default()
    };
    assert!(
        draft
            .credential_mismatch(std::slice::from_ref(&multi))
            .is_none()
    );
    assert!(draft.build_definition(std::slice::from_ref(&multi)).is_ok());
    draft.id = "unlisted".into();
    assert!(
        draft
            .credential_mismatch(std::slice::from_ref(&multi))
            .is_some()
    );
}
