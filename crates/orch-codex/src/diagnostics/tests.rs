use super::stderr::classify;

#[test]
fn classifies_startup_errors_without_returning_provider_text() {
    assert_eq!(
        classify(b"Error: CODEX_HOME points to \"/private/session/.codex\", but that path does not exist"),
        Some("codex_home_missing")
    );
    assert_eq!(
        classify(b"Error: Permission denied (os error 13)"),
        Some("filesystem_permission_denied")
    );
    assert_eq!(
        classify(b"unexpected argument '--listen' found"),
        Some("codex_cli_incompatible")
    );
    assert_eq!(classify(b"Bearer private-auth-value"), None);
    assert_eq!(
        classify(b"WARNING: Refusing to create helper binaries under temporary dir"),
        None
    );
}
