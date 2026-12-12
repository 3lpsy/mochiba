#![cfg(unix)]
use crate::{FileCheck, FileKind, FileRefusal, ensure_private};
use std::os::unix::fs::PermissionsExt;

fn check(path: &std::path::Path, kind: FileKind) -> Result<(), FileRefusal> {
    ensure_private(path, &std::fs::metadata(path).unwrap(), kind)
}

#[test]
fn a_refusal_names_the_path_and_the_check() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("key");
    std::fs::write(&path, b"material").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(check(&path, FileKind::File), Ok(()));
    assert_eq!(
        check(&path, FileKind::Directory).unwrap_err().check,
        FileCheck::NotDirectory
    );

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
    let refusal = check(&path, FileKind::File).unwrap_err();
    assert_eq!(
        refusal.check,
        FileCheck::Mode {
            mode: 0o640,
            offending: 0o040
        }
    );
    let message = refusal.to_string();
    assert!(message.contains(path.to_str().unwrap()) && message.contains("0640"));
    assert!(!message.contains("material"));

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    std::fs::hard_link(&path, directory.path().join("second")).unwrap();
    assert_eq!(
        check(&path, FileKind::File).unwrap_err().check,
        FileCheck::LinkCount(2)
    );
}
