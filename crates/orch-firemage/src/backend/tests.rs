use super::*;

const BOOT: &str = "console=ttyS0 root=/dev/vda rw firemage.seed=1 init=/firemage-init";
const HOSTS: &str = "127.0.0.1 localhost\n192.0.2.1 gateway.firemage.internal # firemage gateway";
const PROXY: &str = "http://192.0.2.1:3128";

#[test]
fn listener_must_belong_to_the_booted_guest_gateway() {
    assert!(Guest::from_boot("root=/dev/vda", HOSTS, PROXY.into()).is_err());
    assert!(Guest::from_boot(BOOT, HOSTS, "http://192.0.2.2:3128".into()).is_err());
    assert!(Guest::from_boot(BOOT, HOSTS, "http://user@192.0.2.1:3128".into()).is_err());
}

#[tokio::test]
async fn harness_stdio_uses_the_guest_proxy_and_ca() {
    let backend = FiremageBackend {
        guest: Guest::from_boot(BOOT, HOSTS, PROXY.into()).unwrap(),
        processes: LocalBackend::new(LocalBackendConfig {
            is_root_allowed: true,
            ..LocalBackendConfig::default()
        }),
    };
    let directory = tempfile::tempdir().unwrap();
    let mut spec = LaunchSpec::new("/bin/sh", directory.path(), directory.path());
    spec.environment
        .insert_plain("HTTPS_PROXY", "http://other.example:3128")
        .unwrap();
    spec.arguments = vec![
        "-c".into(),
        r#"read -r line && printf '%s|%s|%s' "$line" "$HTTPS_PROXY" "$SSL_CERT_FILE""#.into(),
    ];
    let process = backend.spawn(spec).await.unwrap();
    process.write_stdin(b"guest\n").await.unwrap();
    process.close_stdin().await.unwrap();
    let mut output = Vec::new();
    while let Some(chunk) = process.read_stdout().await.unwrap() {
        output.extend_from_slice(&chunk);
    }
    assert!(process.wait().await.unwrap().is_success);
    assert_eq!(
        String::from_utf8(output).unwrap(),
        format!("guest|{PROXY}|/firemage/input/firemage/ca.pem")
    );
    assert_eq!(backend.kind(), BackendKind::Firemage);
}
