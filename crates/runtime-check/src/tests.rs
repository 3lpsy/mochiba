use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::request::Request;
use crate::server::database_url;

// A private work root, as forge-ci prepares it whatever the umask.
fn private() -> tempfile::TempDir {
    tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir()
        .unwrap()
}

fn request(inventory: &[&str], work: PathBuf) -> Request {
    Request {
        schema: 1,
        bundle_root: PathBuf::from("/work/source/__forge_ci_bundle"),
        results_path: work.join("results.json"),
        work_root: work,
        inventory: inventory.iter().map(|case| (*case).to_owned()).collect(),
    }
}

#[test]
fn runtime_check_inventory_names_known_cases_once() {
    let work = private();
    let path = work.path().to_path_buf();
    assert_eq!(
        request(
            &["health", "ui", "data", "layout", "postgres", "runtimes"],
            path.clone()
        )
        .ensure_valid(),
        Ok(())
    );
    for bad in [&[][..], &["health", "health"], &["browser"]] {
        assert!(
            request(bad, path.clone()).ensure_valid().is_err(),
            "{bad:?}"
        );
    }
}

#[test]
fn runtime_check_paths_stay_absolute_disjoint_and_private() {
    let directory = private();
    let work = directory.path().to_path_buf();
    let mut relative = request(&["health"], work.clone());
    relative.bundle_root = PathBuf::from("bundle");
    assert!(relative.ensure_valid().is_err());

    let mut inside = request(&["health"], work.clone());
    inside.bundle_root = work.join("bundle");
    assert!(inside.ensure_valid().is_err());

    let mut elsewhere = request(&["health"], work.clone());
    elsewhere.results_path = PathBuf::from("/tmp/results.json");
    assert!(elsewhere.ensure_valid().is_err());

    let mut bad_schema = request(&["health"], work.clone());
    bad_schema.schema = 2;
    assert!(bad_schema.ensure_valid().is_err());

    std::fs::set_permissions(&work, Permissions::from_mode(0o755)).unwrap();
    assert!(
        request(&["health"], work).ensure_valid().is_err(),
        "a shared work root must be refused"
    );
}

#[test]
fn runtime_check_finds_executable_and_web_dir_in_bundles_and_images() {
    let mut req = request(&["layout"], PathBuf::from("/w"));
    assert_eq!(
        req.executable(),
        PathBuf::from("/work/source/__forge_ci_bundle/bin/gatehouse")
    );
    assert_eq!(req.image_root(), None);
    assert_eq!(req.image_web_dir(), None);

    req.bundle_root = PathBuf::from("/job/source/usr/local");
    assert_eq!(
        req.executable(),
        PathBuf::from("/job/source/usr/local/bin/gatehouse")
    );
    assert_eq!(req.image_root(), Some(Path::new("/job/source")));
    assert_eq!(
        req.image_web_dir(),
        Some(PathBuf::from("/job/source/usr/local/share/mochiba/web"))
    );
}

#[test]
fn runtime_check_builds_sqlite_database_url() {
    assert_eq!(
        database_url(Path::new("/state/server/data")).unwrap(),
        "sqlite:///state/server/data/gatehouse.db?mode=rwc"
    );
}

#[test]
fn runtime_check_read_refuses_symlinks_and_unknown_fields() {
    let dir = private();
    let work = private();
    let json_path = dir.path().join("req.json");
    std::fs::write(
        &json_path,
        serde_json::json!({
            "schema": 1,
            "bundle_root": "/work/source/__forge_ci_bundle",
            "work_root": work.path(),
            "results_path": work.path().join("results.json"),
            "inventory": ["health"],
            "extra": true
        })
        .to_string(),
    )
    .unwrap();
    assert!(Request::read(&json_path).is_err());

    let valid_path = dir.path().join("valid.json");
    std::fs::write(
        &valid_path,
        serde_json::json!({
            "schema": 1,
            "bundle_root": "/work/source/__forge_ci_bundle",
            "work_root": work.path(),
            "results_path": work.path().join("results.json"),
            "inventory": ["health", "ui", "data"]
        })
        .to_string(),
    )
    .unwrap();
    assert!(Request::read(&valid_path).is_ok());

    let link_path = dir.path().join("link.json");
    std::os::unix::fs::symlink(&valid_path, &link_path).unwrap();
    assert!(Request::read(&link_path).is_err());
}

#[test]
fn runtime_check_validates_capabilities_cli_report() {
    let dir = private();
    let mock_bin = dir.path().join("gatehouse");
    std::fs::write(
        &mock_bin,
        r#"#!/bin/sh
if [ "$2" = "capabilities" ]; then
  echo '{"runtime":"docker","capabilities":["process_execution","pty","network_isolation"],"runtime_report":{"limitations":[]},"is_simulated":false}'
elif [ "$2" = "probe" ]; then
  echo '{"harness":"codex","executable":"codex","version":"1.0.0"}'
else
  exit 1
fi
"#,
    )
    .unwrap();
    std::fs::set_permissions(&mock_bin, Permissions::from_mode(0o755)).unwrap();

    assert_eq!(
        crate::qualify::verify_runtime_cli(&mock_bin, "docker,kubernetes", None, Some("codex")),
        Ok(())
    );
    assert!(crate::qualify::verify_runtime_cli(&mock_bin, "libvirt", None, None).is_err());
}

#[test]
fn runtime_check_allows_legitimate_data_dir_entries_only() {
    for allowed in [
        "attachments",
        "gatehouse.db",
        "gatehouse.db-wal",
        "identity",
        "vapid.key",
        "vault.key",
        "workspace-artifacts-v1-abc123",
    ] {
        assert!(
            crate::cases::is_allowed_data_entry(allowed),
            "expected {allowed} to be allowed"
        );
    }
    for disallowed in ["stray", "workspace-artifacts-v2-abc", "tmp"] {
        assert!(
            !crate::cases::is_allowed_data_entry(disallowed),
            "expected {disallowed} to be rejected"
        );
    }
}
