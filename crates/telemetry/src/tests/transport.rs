use crate::{TracingRuntime, TracingSettings, transport::ExportClient};
use std::{fs, path::Path};

const CA: &[u8] = include_bytes!("fixtures/isrg-root-x1.pem");
const ENDPOINT: &str = "https://collector.example.invalid/v1/traces";

fn client(path: Option<&Path>) -> Result<ExportClient, String> {
    ExportClient::new(ENDPOINT, http::HeaderMap::new(), path)
}

fn pem(label: &str, body: &str) -> String {
    format!("-----BEGIN {label}-----\n{body}\n-----END {label}-----\n")
}

#[test]
fn public_ca_is_explicit_and_validates_without_network_or_private_permissions() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("collector-ca.pem");
    assert!(client(None).is_ok());
    assert!(client(Some(&path)).is_err());
    fs::write(&path, CA).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    }
    assert!(client(Some(&path)).is_ok());
    fs::write(&path, [b" \r\n".as_slice(), CA].concat()).unwrap();
    assert!(client(Some(&path)).is_ok());
    fs::write(&path, CA.repeat(16)).unwrap();
    assert!(client(Some(&path)).is_ok());
    fs::write(&path, CA.repeat(17)).unwrap();
    assert!(client(Some(&path)).is_err());
}

#[test]
fn explicit_ca_refuses_noncertificate_blocks_malformed_der_and_incomplete_bundles() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("private-ca-canary.pem");
    let mut invalid = vec![
        Vec::new(),
        b" \r\n".to_vec(),
        vec![b' '; 65537],
        vec![0xff],
        pem("CERTIFICATE", "AA==").into_bytes(),
        b"-----BEGIN CERTIFICATE-----\nAA==\n".to_vec(),
        [CA, b"private-ca-canary"].concat(),
    ];
    for label in [
        "PRIVATE KEY",
        "RSA PRIVATE KEY",
        "EC PRIVATE KEY",
        "PUBLIC KEY",
        "X509 CRL",
    ] {
        invalid.push([CA, pem(label, "AA==").as_bytes()].concat());
    }
    for bytes in invalid {
        fs::write(&path, bytes).unwrap();
        let error = client(Some(&path)).unwrap_err();
        assert!(!error.contains("private-ca-canary"));
    }
}

#[test]
fn enabled_runtime_does_not_ignore_an_invalid_explicit_ca() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("collector-ca.pem");
    fs::write(&path, b"invalid").unwrap();
    let settings = TracingSettings {
        enabled: true,
        endpoint: ENDPOINT.into(),
        ca_file: Some(path),
        ..Default::default()
    };
    assert!(settings.validate().is_ok());
    assert!(TracingRuntime::new(&settings, "9.8.7", None).is_err());
}

#[cfg(unix)]
#[test]
fn public_ca_allows_projected_links_but_refuses_nonregular_descriptors() {
    use std::os::unix::fs::symlink;

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("collector-ca.pem");
    fs::write(&path, CA).unwrap();
    let link = directory.path().join("projected-ca.pem");
    symlink(&path, &link).unwrap();
    assert!(client(Some(&link)).is_ok());
    assert!(client(Some(directory.path())).is_err());
    let fifo = directory.path().join("fifo");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );
    assert!(client(Some(&fifo)).is_err());
}
