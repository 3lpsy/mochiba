use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn spec(home: &std::path::Path, harness: HarnessKind) -> LaunchSpec {
    let mut spec = LaunchSpec::new("harness", "/workspace", home);
    let content = match harness {
        HarnessKind::Claude => {
            r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"test-claude","refreshToken":"refresh"}}"#
        }
        _ => r#"{"tokens":{"access_token":"test-codex","refresh_token":"refresh"}}"#,
    };
    spec.auth_files.push(HarnessAuthFile {
        harness,
        content: SecretString::new(content),
    });
    spec
}
fn home() -> tempfile::TempDir {
    let home = tempfile::tempdir().unwrap();
    std::fs::set_permissions(home.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    home
}

#[test]
fn claude_subscription_requires_the_inference_scope_used_by_the_native_cli() {
    for oauth in [
        serde_json::json!({"accessToken":"fixture"}),
        serde_json::json!({"accessToken":"fixture","scopes":[]}),
        serde_json::json!({"accessToken":"fixture","scopes":["user:profile"]}),
        serde_json::json!({"accessToken":"","scopes":["user:inference"]}),
    ] {
        let file = HarnessAuthFile {
            harness: HarnessKind::Claude,
            content: SecretString::new(serde_json::json!({"claudeAiOauth":oauth}).to_string()),
        };
        assert!(file.ensure_valid().is_err());
    }
    let file = HarnessAuthFile {
        harness: HarnessKind::Claude,
        content: SecretString::new(
            r#"{"claudeAiOauth":{"accessToken":"fixture","scopes":["user:inference"],"expiresAt":1,"refreshToken":"refresh"}}"#,
        ),
    };
    // Expired access tokens may still be refreshed by Claude; preserve the entire snapshot.
    assert!(file.ensure_valid().is_ok());
}
#[test]
fn snapshot_uses_fixed_private_file_and_is_not_an_environment_value() {
    for (harness, path) in [
        (HarnessKind::Claude, ".claude/.credentials.json"),
        (HarnessKind::Codex, ".codex/auth.json"),
    ] {
        let home = home();
        let spec = spec(home.path(), harness);
        prepare_auth_files(&spec).unwrap();
        let file = home.path().join(path);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            spec.auth_files[0].content.expose_secret()
        );
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(spec.environment.len(), 0);
        assert!(!format!("{spec:?}").contains("test-claude"));
        assert!(prepare_auth_files(&spec).is_err());
    }
}
#[test]
fn snapshot_refuses_symlink_directories_and_invalid_auth() {
    let home = home();
    let external = tempfile::tempdir().unwrap();
    symlink(external.path(), home.path().join(".claude")).unwrap();
    assert!(prepare_auth_files(&spec(home.path(), HarnessKind::Claude)).is_err());
    assert!(!external.path().join(".credentials.json").exists());
    let mut spec = spec(home.path(), HarnessKind::Codex);
    spec.auth_files[0].content = SecretString::new("{\"unrelated\":true}");
    assert!(prepare_auth_files(&spec).is_err());
    assert!(!home.path().join(".codex").exists());
}
#[test]
fn container_snapshot_targets_only_the_session_home_mount() {
    let home = home();
    let mut spec = spec(std::path::Path::new("/home/agent"), HarnessKind::Codex);
    spec.container_image = Some(format!(
        "registry.example.test/harness@sha256:{}",
        "a".repeat(64)
    ));
    spec.mounts.push(crate::Mount {
        source: home.path().to_path_buf(),
        target: "/home/agent".into(),
        is_read_only: false,
    });
    prepare_auth_files(&spec).unwrap();
    assert!(home.path().join(".codex/auth.json").is_file());
}

#[test]
fn mount_backed_non_container_snapshot_targets_writable_session_home_mount() {
    let home_dir = home();
    let mut spec = spec(std::path::Path::new("/home/agent"), HarnessKind::Claude);
    assert!(spec.container_image.is_none());
    spec.mounts.push(crate::Mount {
        source: home_dir.path().to_path_buf(),
        target: "/home/agent".into(),
        is_read_only: false,
    });
    prepare_auth_files(&spec).unwrap();
    let staged = home_dir.path().join(".claude/.credentials.json");
    assert!(staged.is_file());
    assert_eq!(
        std::fs::metadata(&staged).unwrap().permissions().mode() & 0o777,
        0o600
    );

    // Non-empty mounts without a writable session-home mount must fail closed.
    let workspace_dir = home();
    let mut missing_home = spec;
    missing_home.mounts = vec![crate::Mount {
        source: workspace_dir.path().to_path_buf(),
        target: "/workspace".into(),
        is_read_only: false,
    }];
    assert!(matches!(
        prepare_auth_files(&missing_home),
        Err(RuntimeError::Unsupported(_))
    ));

    // Read-only home mount also fails closed.
    missing_home.mounts.push(crate::Mount {
        source: home_dir.path().to_path_buf(),
        target: "/home/agent".into(),
        is_read_only: true,
    });
    assert!(matches!(
        prepare_auth_files(&missing_home),
        Err(RuntimeError::Unsupported(_))
    ));
}

#[test]
fn codex_subscription_snapshot_rejects_competing_api_authentication() {
    for value in [
        r#"{"OPENAI_API_KEY":"other-key","auth_mode":"apikey","tokens":{"access_token":"token"}}"#,
        r#"{"auth_mode":"apikey","tokens":{"access_token":"token"}}"#,
        r#"{"OPENAI_API_KEY":"other-key","tokens":{"access_token":"token"}}"#,
    ] {
        assert!(
            HarnessAuthFile {
                harness: HarnessKind::Codex,
                content: SecretString::new(value)
            }
            .ensure_valid()
            .is_err()
        );
    }
    assert!(
        HarnessAuthFile {
            harness: HarnessKind::Codex,
            content: SecretString::new(
                r#"{"OPENAI_API_KEY":null,"auth_mode":"chatgpt","tokens":{"access_token":"token"}}"#
            )
        }
        .ensure_valid()
        .is_ok()
    );
}

#[test]
fn refreshed_snapshot_detects_valid_changes_and_skips_unchanged_files() {
    for (harness, path, updated) in [
        (
            HarnessKind::Claude,
            ".claude/.credentials.json",
            r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"refreshed-claude","refreshToken":"new-refresh"}}"#,
        ),
        (
            HarnessKind::Codex,
            ".codex/auth.json",
            r#"{"auth_mode":"chatgpt","tokens":{"access_token":"refreshed-codex","refresh_token":"new-refresh"}}"#,
        ),
    ] {
        let home = home();
        let spec = spec(home.path(), harness);
        let initial_digest = auth_file_digest(&spec.auth_files[0].content);
        prepare_auth_files(&spec).unwrap();
        assert_eq!(
            read_refreshed_auth_file(
                home.path(),
                &RuntimeIdentity::Current,
                harness,
                &initial_digest
            )
            .unwrap(),
            None
        );
        std::fs::write(home.path().join(path), updated).unwrap();
        let refreshed = read_refreshed_auth_file(
            home.path(),
            &RuntimeIdentity::Current,
            harness,
            &initial_digest,
        )
        .unwrap()
        .expect("refreshed auth should be returned");
        assert_eq!(refreshed.harness, harness);
        assert_eq!(refreshed.content.expose_secret(), updated);
    }
}

#[test]
fn refreshed_snapshot_rejects_symlinks_hardlinks_oversized_and_malformed_files() {
    let home_dir = home();
    let spec = spec(home_dir.path(), HarnessKind::Claude);
    let initial_digest = auth_file_digest(&spec.auth_files[0].content);
    prepare_auth_files(&spec).unwrap();
    let target = home_dir.path().join(".claude/.credentials.json");

    // Malformed JSON
    std::fs::write(&target, "{not-json").unwrap();
    assert!(
        read_refreshed_auth_file(
            home_dir.path(),
            &RuntimeIdentity::Current,
            HarnessKind::Claude,
            &initial_digest,
        )
        .is_err()
    );

    // Oversized file (> 64 KiB)
    let big = format!(
        r#"{{"claudeAiOauth":{{"scopes":["user:inference"],"accessToken":"{}"}}}}"#,
        "a".repeat(70_000)
    );
    std::fs::write(&target, big).unwrap();
    assert!(
        read_refreshed_auth_file(
            home_dir.path(),
            &RuntimeIdentity::Current,
            HarnessKind::Claude,
            &initial_digest,
        )
        .is_err()
    );

    // Hardlink (nlink > 1)
    let valid_refreshed =
        r#"{"claudeAiOauth":{"scopes":["user:inference"],"accessToken":"hardlink-token"}}"#;
    std::fs::write(&target, valid_refreshed).unwrap();
    let alias = home_dir.path().join("alias.json");
    std::fs::hard_link(&target, &alias).unwrap();
    assert!(
        read_refreshed_auth_file(
            home_dir.path(),
            &RuntimeIdentity::Current,
            HarnessKind::Claude,
            &initial_digest,
        )
        .is_err()
    );
    std::fs::remove_file(&alias).unwrap();

    // Symlinked file
    let external = tempfile::tempdir().unwrap();
    let external_file = external.path().join("creds.json");
    std::fs::write(&external_file, valid_refreshed).unwrap();
    std::fs::remove_file(&target).unwrap();
    symlink(&external_file, &target).unwrap();
    assert!(
        read_refreshed_auth_file(
            home_dir.path(),
            &RuntimeIdentity::Current,
            HarnessKind::Claude,
            &initial_digest,
        )
        .is_err()
    );
}
