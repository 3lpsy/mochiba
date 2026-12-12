#[cfg(unix)]
#[test]
fn stale_sweep_preserves_live_unknown_and_symlinked_directories() {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = tempfile::tempdir().unwrap();
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).unwrap();
    let live = CacheDirectory::create(root.path()).unwrap();
    let live_path = live.path().to_owned();
    let abandoned = CacheDirectory::create(root.path()).unwrap();
    let CacheDirectory {
        directory,
        _lock: orphan_lock,
    } = abandoned;
    let abandoned_path = directory.keep();
    fs::write(
        abandoned_path.join("snapshot.bundle"),
        b"private cache fixture",
    )
    .unwrap();
    drop(orphan_lock);
    let unknown = root.path().join(format!("{PREFIX}unknown"));
    fs::create_dir(&unknown).unwrap();
    fs::set_permissions(&unknown, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(unknown.join("preserve"), b"unknown directory").unwrap();
    let alias = root.path().join(format!("{PREFIX}alias"));
    symlink(&unknown, &alias).unwrap();
    let legacy = root.path().join("workspace-artifacts-legacy");
    fs::create_dir(&legacy).unwrap();
    let next = CacheDirectory::create(root.path()).unwrap();
    assert!(live_path.exists());
    assert!(!abandoned_path.exists());
    assert!(unknown.join("preserve").exists());
    assert!(
        fs::symlink_metadata(&alias)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(legacy.exists());
    drop(next);
    drop(live);
    assert!(!live_path.exists());
}
