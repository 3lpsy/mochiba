use std::fs;

use gatehouse_wire::{AssetKind, AssetPlacement, ResolvedAsset};
use tempfile::TempDir;

use crate::{AssetError, AssetMaterializer};

#[test]
fn materializes_verified_assets_under_the_selected_root() {
    let temporary = TempDir::new().unwrap();
    let home = temporary.path().join("home");
    let workspace = temporary.path().join("workspace");
    let asset = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Workspace,
        "config/AGENTS.md",
        b"instructions".to_vec(),
    );
    let result = AssetMaterializer::new(&home, &workspace)
        .materialize(&[asset])
        .unwrap();
    assert_eq!(result.files.len(), 1);
    assert_eq!(
        fs::read(workspace.join("config/AGENTS.md")).unwrap(),
        b"instructions"
    );
}

#[test]
fn refuses_to_replace_existing_workspace_content() {
    let temporary = TempDir::new().unwrap();
    let home = temporary.path().join("home");
    let workspace = temporary.path().join("workspace");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(workspace.join("AGENTS.md"), "owned by user").unwrap();
    let asset = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Workspace,
        "AGENTS.md",
        b"managed".to_vec(),
    );
    let error = AssetMaterializer::new(home, workspace)
        .materialize(&[asset])
        .unwrap_err();
    assert!(matches!(error, AssetError::TargetExists(_)));
}

#[cfg(unix)]
#[test]
fn refuses_symlinked_parent_directories() {
    use std::os::unix::fs::symlink;

    let temporary = TempDir::new().unwrap();
    let home = temporary.path().join("home");
    let workspace = temporary.path().join("workspace");
    let outside = temporary.path().join("outside");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&outside).unwrap();
    symlink(&outside, workspace.join("escape")).unwrap();
    let asset = ResolvedAsset::new(
        AssetKind::Configuration,
        AssetPlacement::Workspace,
        "escape/config.toml",
        b"safe".to_vec(),
    );
    let error = AssetMaterializer::new(home, workspace)
        .materialize(&[asset])
        .unwrap_err();
    assert!(matches!(error, AssetError::UnsafePath(_)));
}

#[test]
fn enforces_collection_size_before_writing() {
    let temporary = TempDir::new().unwrap();
    let asset = ResolvedAsset::new(
        AssetKind::Configuration,
        AssetPlacement::Home,
        "config.toml",
        vec![0; 8],
    );
    let error = AssetMaterializer::new(
        temporary.path().join("home"),
        temporary.path().join("workspace"),
    )
    .with_max_total_bytes(4)
    .materialize(&[asset])
    .unwrap_err();
    assert!(matches!(error, AssetError::CollectionTooLarge { limit: 4 }));
}

#[test]
fn cleanup_retains_workspace_assets_without_reading_or_unlinking_them() {
    let temporary = TempDir::new().unwrap();
    let home = temporary.path().join("home");
    let workspace = temporary.path().join("workspace");
    let first = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Workspace,
        "AGENTS.md",
        b"managed".to_vec(),
    );
    let second = ResolvedAsset::new(
        AssetKind::Configuration,
        AssetPlacement::Workspace,
        ".agent/config.toml",
        b"managed".to_vec(),
    );
    let mut result = AssetMaterializer::new(home, &workspace)
        .materialize(&[first, second])
        .unwrap();
    fs::write(workspace.join("AGENTS.md"), "changed by harness").unwrap();
    let cleanup = result.cleanup_workspace().unwrap();
    assert!(
        cleanup.removed.is_empty(),
        "not empty: {:?}",
        cleanup.removed
    );
    assert_eq!(cleanup.retained.len(), 2);
    assert!(workspace.join("AGENTS.md").exists());
    assert!(workspace.join(".agent/config.toml").exists());
}

#[cfg(unix)]
#[test]
fn cleanup_reports_a_dangling_symlink_replacement() {
    use std::os::unix::fs::symlink;

    let temporary = TempDir::new().unwrap();
    let workspace = temporary.path().join("workspace");
    let asset = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Workspace,
        "AGENTS.md",
        b"managed".to_vec(),
    );
    let mut result = AssetMaterializer::new(temporary.path().join("home"), &workspace)
        .materialize(&[asset])
        .unwrap();
    fs::remove_file(workspace.join("AGENTS.md")).unwrap();
    symlink("missing", workspace.join("AGENTS.md")).unwrap();

    let cleanup = result.cleanup_workspace().unwrap();
    assert_eq!(cleanup.retained, vec![workspace.join("AGENTS.md")]);
    assert!(fs::symlink_metadata(workspace.join("AGENTS.md")).is_ok());
}

struct MockAssetSource;
impl crate::AssetSource for MockAssetSource {
    fn fetch(
        &self,
        _: &crate::RemoteAsset,
        credential: Option<&orch_runtime::SecretString>,
        _: usize,
    ) -> Result<Vec<u8>, crate::AssetFetchError> {
        assert!(credential.is_none());
        Ok(b"managed".to_vec())
    }
}
struct NoCredentials;
impl orch_secrets::CredentialBroker for NoCredentials {
    fn redeem(
        &self,
        _: &gatehouse_wire::CredentialLease,
        _: &orch_secrets::SessionCredentialScope,
        _: u64,
    ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
        Err(orch_secrets::SecretError::Denied)
    }
}

#[test]
fn fetched_assets_verify_digest_before_any_installation() {
    let temporary = TempDir::new().unwrap();
    let home = temporary.path().join("home");
    let workspace = temporary.path().join("workspace");
    let materializer = AssetMaterializer::new(&home, &workspace);
    let scope = orch_secrets::SessionCredentialScope {
        actor_id: gatehouse_wire::ActorId::new(),
        session_id: gatehouse_wire::SessionId::new(),
        orchestrator_id: "orch".into(),
        profile_id: gatehouse_wire::ProfileId::new(),
        harness: gatehouse_wire::HarnessKind::OpenCode,
    };
    let reference = ResolvedAsset::new(
        AssetKind::Skill,
        AssetPlacement::Home,
        "skills/example/SKILL.md",
        b"managed".to_vec(),
    );
    let asset = crate::RemoteAsset {
        kind: reference.kind,
        placement: reference.placement,
        target: reference.target,
        sha256: reference.sha256,
        source_id: "source".into(),
        revision: "commit-123".into(),
        locator: "skills/example/SKILL.md".into(),
        is_approved: false,
        credential: None,
    };
    let invalid = crate::RemoteAsset {
        sha256: "0".repeat(64),
        target: "skills/other/SKILL.md".into(),
        ..asset.clone()
    };
    assert!(
        crate::fetch_and_materialize(
            &MockAssetSource,
            &NoCredentials,
            &scope,
            &[asset.clone(), invalid],
            &materializer,
            100
        )
        .is_err()
    );
    assert!(!home.exists());
    let installed = crate::fetch_and_materialize(
        &MockAssetSource,
        &NoCredentials,
        &scope,
        std::slice::from_ref(&asset),
        &materializer,
        100,
    )
    .unwrap();
    assert_eq!(installed.files.len(), 1);
    let skill = crate::RemoteAsset {
        placement: AssetPlacement::Harness,
        target: "harness-skill/SKILL.md".into(),
        ..asset
    };
    let installed = crate::fetch_and_materialize(
        &MockAssetSource,
        &NoCredentials,
        &scope,
        &[skill],
        &materializer,
        100,
    )
    .unwrap();
    assert_eq!(
        installed.files[0].path,
        home.join(".config/opencode/skills/harness-skill/SKILL.md")
    );
}

#[cfg(unix)]
#[test]
fn session_home_identity_preserves_current_owner_and_rejects_links() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let temporary = tempfile::tempdir().unwrap();
    let home = temporary.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(home.join("config")).unwrap();
    std::fs::write(home.join("config/asset"), "content").unwrap();
    let metadata = std::fs::metadata(&home).unwrap();
    crate::ensure_home_identity(&home, metadata.uid(), metadata.gid()).unwrap();
    symlink("/etc/passwd", home.join("escape")).unwrap();
    assert!(crate::ensure_home_identity(&home, metadata.uid(), metadata.gid()).is_err());
}

#[cfg(unix)]
#[test]
fn unprivileged_daemon_rejects_unavailable_session_identity() {
    use std::os::unix::fs::MetadataExt;
    let temporary = tempfile::tempdir().unwrap();
    let metadata = std::fs::metadata(temporary.path()).unwrap();
    if metadata.uid() != 0 {
        assert!(crate::ensure_home_identity(temporary.path(), 0, metadata.gid()).is_err());
    }
}

#[test]
fn managed_skills_use_each_harness_native_home_directory() {
    let asset = ResolvedAsset::new(
        AssetKind::Skill,
        AssetPlacement::Harness,
        "review/SKILL.md",
        b"# Review".to_vec(),
    );
    for (harness, prefix) in [
        (gatehouse_wire::HarnessKind::Claude, ".claude/skills"),
        (gatehouse_wire::HarnessKind::Codex, ".agents/skills"),
        (
            gatehouse_wire::HarnessKind::OpenCode,
            ".config/opencode/skills",
        ),
    ] {
        let resolved = crate::resolve_harness_skills(harness, std::slice::from_ref(&asset));
        assert_eq!(resolved[0].target, format!("{prefix}/review/SKILL.md"));
        assert_eq!(resolved[0].placement, AssetPlacement::Home);
        assert_eq!(resolved[0].sha256, asset.sha256);
    }
}

struct CountingBroker(std::sync::atomic::AtomicUsize);
impl orch_secrets::CredentialBroker for CountingBroker {
    fn redeem(
        &self,
        _: &gatehouse_wire::CredentialLease,
        _: &orch_secrets::SessionCredentialScope,
        _: u64,
    ) -> Result<orch_runtime::SecretString, orch_secrets::SecretError> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(orch_runtime::SecretString::new("asset-token"))
    }
}

struct AuthCheckingSource;
impl crate::AssetSource for AuthCheckingSource {
    fn fetch(
        &self,
        asset: &crate::RemoteAsset,
        credential: Option<&orch_runtime::SecretString>,
        _: usize,
    ) -> Result<Vec<u8>, crate::AssetFetchError> {
        assert_eq!(
            credential.map(orch_runtime::SecretString::expose_secret),
            Some("asset-token")
        );
        Ok(asset.locator.as_bytes().to_vec())
    }
}

#[allow(clippy::too_many_lines)]
#[test]
fn fetch_and_materialize_with_inline_deduplicates_leases_and_rejects_conflicts_before_writes() {
    let temporary = TempDir::new().unwrap();
    let home = temporary.path().join("home");
    let workspace = temporary.path().join("workspace");
    let materializer = AssetMaterializer::new(&home, &workspace).with_max_total_bytes(64);
    let scope = orch_secrets::SessionCredentialScope {
        actor_id: gatehouse_wire::ActorId::new(),
        session_id: gatehouse_wire::SessionId::new(),
        orchestrator_id: "orch".into(),
        profile_id: gatehouse_wire::ProfileId::new(),
        harness: gatehouse_wire::HarnessKind::Claude,
    };
    let lease = gatehouse_wire::CredentialLease {
        credential_id: "asset-cred".into(),
        version: 1,
        actor_id: scope.actor_id,
        session_id: scope.session_id,
        orchestrator_id: scope.orchestrator_id.clone(),
        profile_id: scope.profile_id,
        harness: scope.harness,
        environment_name: "ASSET_AUTH".into(),
        purpose: gatehouse_wire::CredentialPurpose::AssetFetch,
        recipient: "bundle".into(),
        expires_at_unix_seconds: 500,
    };
    let remote = |locator: &str, target: &str| {
        let reference = ResolvedAsset::new(
            AssetKind::Command,
            AssetPlacement::Home,
            target,
            locator.as_bytes().to_vec(),
        );
        crate::RemoteAsset {
            kind: reference.kind,
            placement: reference.placement,
            target: reference.target,
            sha256: reference.sha256,
            source_id: "bundle".into(),
            revision: "v1".into(),
            locator: locator.into(),
            is_approved: false,
            credential: Some(lease.clone()),
        }
    };
    let remotes = vec![
        remote("a.md", "commands/a.md"),
        remote("b.md", "commands/b.md"),
        remote("c.md", "commands/c.md"),
    ];
    // Duplicate target across inline + remote must fail before writing anything to disk.
    let colliding = ResolvedAsset::new(
        AssetKind::Command,
        AssetPlacement::Home,
        "commands/a.md",
        b"inline".to_vec(),
    );
    let broker = CountingBroker(std::sync::atomic::AtomicUsize::new(0));
    assert!(
        crate::fetch_and_materialize_with_inline(
            &AuthCheckingSource,
            &broker,
            &scope,
            &[colliding],
            &remotes,
            &materializer,
            100
        )
        .is_err()
    );
    assert!(!home.exists());
    assert_eq!(broker.0.load(std::sync::atomic::Ordering::SeqCst), 1);

    // Combined size exceeding collection limit must fail before writing anything.
    let big_inline = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Home,
        "big.md",
        vec![b'x'; 60],
    );
    assert!(
        crate::fetch_and_materialize_with_inline(
            &AuthCheckingSource,
            &broker,
            &scope,
            &[big_inline],
            &remotes,
            &materializer,
            100
        )
        .is_err()
    );
    assert!(!home.exists());

    // Valid inline + multi-file remote materializes cleanly with one lease redemption.
    let ok_inline = ResolvedAsset::new(
        AssetKind::Instruction,
        AssetPlacement::Home,
        "ok.md",
        b"ok".to_vec(),
    );
    let fresh_broker = CountingBroker(std::sync::atomic::AtomicUsize::new(0));
    let installed = crate::fetch_and_materialize_with_inline(
        &AuthCheckingSource,
        &fresh_broker,
        &scope,
        &[ok_inline],
        &remotes,
        &materializer,
        100,
    )
    .unwrap();
    assert_eq!(installed.files.len(), 4);
    assert_eq!(fresh_broker.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert_eq!(std::fs::read(home.join("commands/b.md")).unwrap(), b"b.md");
}
