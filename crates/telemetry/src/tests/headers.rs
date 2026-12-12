#[cfg(unix)]
#[test]
fn opened_secret_descriptor_is_bounded_private_and_allows_projected_links() {
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
    };
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("headers");
    fs::write(&path, br#"{"authorization":"Bearer private"}"#).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let link = directory.path().join("projected");
    symlink(&path, &link).unwrap();
    assert!(super::headers::read(Some(&link)).unwrap()["authorization"].is_sensitive());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o604)).unwrap();
    assert!(super::headers::read(Some(&link)).is_err());
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(&path, vec![b' '; 8193]).unwrap();
    assert!(super::headers::read(Some(&link)).is_err());
    assert!(super::headers::read(Some(directory.path())).is_err());
    let fifo = directory.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert!(super::headers::read(Some(&fifo)).is_err());
}
