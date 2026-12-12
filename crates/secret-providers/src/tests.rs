use super::*;

#[tokio::test]
async fn resolves_named_bitwarden_field_and_passes_self_hosted_origin() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let cli = dir.path().join("bws");
    let key = dir.path().join("token");
    let config = dir.path().join("sources.toml");
    std::fs::write(&key, "fixture-key\n").unwrap();
    std::fs::write(&cli, "#!/bin/sh\n[ \"$BWS_ACCESS_TOKEN\" = fixture-key ] && [ \"$4\" = --server-url ] && [ \"$5\" = https://secrets.example/ ] || exit 1\nprintf '%s' '{\"value\":\"fixture-value\"}'\n").unwrap();
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cfg = format!(
        "[sources.build]\nprovider='bitwarden'\nexecutable='{}'\ntoken_file='{}'\nserver='https://secrets.example'\nsecret_id='bf729fa7-641e-4db9-bfab-7795b2c8426b'\n",
        cli.display(),
        key.display()
    );
    std::fs::write(&config, &cfg).unwrap();
    let catalog = SecretProviders::load(&config).unwrap();
    assert_eq!(
        catalog.resolve("build").await.unwrap().as_str(),
        "fixture-value"
    );
    assert!(catalog.resolve("another").await.is_err());
    std::fs::write(&config, cfg.replace("https://", "http://")).unwrap();
    assert!(SecretProviders::load(&config).is_err());
}
