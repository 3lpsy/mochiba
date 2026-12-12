use super::*;
#[test]
fn repository_scope_is_canonical_and_full_path() {
    assert_eq!(
        git_credential_recipient("https://EXAMPLE.com:443/team/a.git").unwrap(),
        git_credential_recipient("https://example.com/team/a.git").unwrap()
    );
    assert_ne!(
        git_credential_recipient("https://example.com/team/a.git").unwrap(),
        git_credential_recipient("https://example.com/team/b.git").unwrap()
    );
    for invalid in [
        "http://example.com/a",
        "file:///tmp/repo",
        "https://user:token@example.com/a",
        "https://example.com/a?token=secret",
        "https://example.com/",
        "ssh://git:secret@example.com/a",
    ] {
        assert!(canonical_git_repository(invalid).is_err());
    }
}
#[test]
fn git_values_require_matching_type_and_safe_fields() {
    let key = GitCredentialBinding {
        repository: "ssh://git@example.com/team/a.git".into(),
        kind: GitCredentialKind::HttpsToken,
    };
    assert!(key.ensure_valid().is_err());
    let valid = GitCredentialValue::HttpsToken {
        username: "oauth2".into(),
        token: "synthetic-token".into(),
    };
    assert!(valid.ensure_kind(GitCredentialKind::HttpsToken).is_ok());
    assert!(valid.ensure_kind(GitCredentialKind::SshKey).is_err());
    for username in ["", "a:b", "line\nbreak"] {
        assert!(
            GitCredentialValue::HttpsToken {
                username: username.into(),
                token: "token".into()
            }
            .ensure_kind(GitCredentialKind::HttpsToken)
            .is_err()
        );
    }
}
