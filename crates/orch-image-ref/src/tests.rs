use crate::{ImageReferenceError, ensure_digest_pinned, sha256_hex};

fn digest() -> String {
    "a".repeat(64)
}

#[test]
fn accepts_digest_pinned_repository_forms() {
    for name in [
        "agent",
        "org/agent:stable",
        "registry.example:5000/org/agent",
    ] {
        assert!(ensure_digest_pinned(&format!("{name}@sha256:{}", digest())).is_ok());
    }
}

#[test]
fn rejects_mutable_ambiguous_and_option_like_forms() {
    for reference in [
        "agent:latest".to_owned(),
        format!("--privileged@sha256:{}", digest()),
        format!("org//agent@sha256:{}", digest()),
        format!("org/agent:@sha256:{}", digest()),
        format!("org/agent@sha256:{}", "A".repeat(64)),
    ] {
        assert!(ensure_digest_pinned(&reference).is_err(), "{reference}");
    }
}

#[test]
fn reports_digest_shape_separately() {
    assert_eq!(
        ensure_digest_pinned("agent@sha256:abc"),
        Err(ImageReferenceError::InvalidDigest)
    );
}

#[test]
fn sha256_hex_extracts_digest_and_rejects_unpinned_refs() {
    let hex = digest();
    let reference = format!("registry.example:5000/org/agent:stable@sha256:{hex}");
    assert_eq!(sha256_hex(&reference), Ok(hex.as_str()));
    assert_eq!(
        sha256_hex("org/agent:latest"),
        Err(ImageReferenceError::MissingDigest)
    );
    assert_eq!(
        sha256_hex("org/agent@sha256:abc"),
        Err(ImageReferenceError::InvalidDigest)
    );
    assert_eq!(
        sha256_hex(&format!("--bad@sha256:{hex}")),
        Err(ImageReferenceError::InvalidName)
    );
}
