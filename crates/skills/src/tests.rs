use std::sync::Arc;

use axum::{Router, http::StatusCode, routing::get};
use gatehouse_wire::{
    AssetKind, AssetPlacement, AssetRefreshPolicy, MAX_ASSET_BYTES, SkillDefinition, SkillSource,
};
use mochiba_state::{GitHostKind, RemoteAssetFetchPolicy, service::digest};
use tokio::net::TcpListener;

use super::{
    blobs::{load_blob, store_blobs},
    catalog::resolve_target,
    fetch::fetch_source,
    oci_auth::parse_bearer_challenge,
    oci_layer::extract_layer,
    source_url::{ensure_url, git_archive_url, is_public, parse_oci_reference},
    tar_extract::{ExtractOptions, extract_gzip},
    validation::ensure_definition,
};

fn build_tar_gz_with_dirs(dirs: &[&str], entries: &[(&str, &[u8])], add_symlink: bool) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for dir in dirs {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Directory);
        header.set_size(0);
        header.set_mode(0o755);
        header.set_cksum();
        tar.append_data(&mut header, dir, &[][..]).unwrap();
    }
    for (path, content) in entries {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, path, *content).unwrap();
    }
    if add_symlink {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_link_name("/etc/passwd").unwrap();
        header.set_cksum();
        tar.append_data(&mut header, "repo/review/link", &[][..])
            .unwrap();
    }
    let bytes = tar.into_inner().unwrap();
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    std::io::Write::write_all(&mut encoder, &bytes).unwrap();
    encoder.finish().unwrap()
}

fn build_tar_gz(entries: &[(&str, &[u8])], add_symlink: bool) -> Vec<u8> {
    build_tar_gz_with_dirs(&[], entries, add_symlink)
}

#[test]
fn remote_sources_reject_private_networks_and_unsafe_urls() {
    let policy = RemoteAssetFetchPolicy::default();
    for address in [
        "127.0.0.1",
        "10.1.2.3",
        "169.254.169.254",
        "100.64.0.1",
        "::1",
        "::ffff:127.0.0.1",
        "fe80::1",
        "fd00::1",
    ] {
        assert!(!is_public(address.parse().unwrap()), "{address}");
    }
    assert!(is_public("8.8.8.8".parse().unwrap()));
    for url in [
        "http://example.com/a",
        "https://user:pass@example.com/a",
        "file:///tmp/SKILL.md",
        "https://example.com:8443/a",
        "https://example.com/a#frag",
    ] {
        assert!(ensure_url(url, &policy).is_err(), "{url}");
    }
    assert!(
        git_archive_url(
            "https://github.com/example/skills.git",
            "main",
            "../secret",
            &policy
        )
        .is_err()
    );
    assert_eq!(
        git_archive_url(
            "https://github.com/example/skills.git",
            "release/v1.0",
            "review/SKILL.md",
            &policy
        )
        .unwrap()
        .as_str(),
        "https://codeload.github.com/example/skills/tar.gz/release/v1.0"
    );
    assert_eq!(
        git_archive_url(
            "https://gitlab.com/org/sub/skills.git",
            "feat/team",
            "review",
            &policy
        )
        .unwrap()
        .as_str(),
        "https://gitlab.com/org/sub/skills/-/archive/feat/team/archive.tar.gz"
    );
    let mut custom_policy = RemoteAssetFetchPolicy::default();
    custom_policy
        .allowed_git_hosts
        .insert("git.example.test".into(), GitHostKind::ForgejoGitea);
    assert_eq!(
        git_archive_url(
            "https://git.example.test/team/skills.git",
            "main",
            "review",
            &custom_policy
        )
        .unwrap()
        .as_str(),
        "https://git.example.test/team/skills/archive/main.tar.gz"
    );
}

#[test]
fn oci_reference_and_bearer_challenge_parsing() {
    let policy = RemoteAssetFetchPolicy::default();
    let hex = "a".repeat(64);
    assert!(parse_oci_reference(&format!("library/skills@sha256:{hex}"), &policy).is_err());
    assert!(parse_oci_reference("ghcr.io/org/skills:latest", &policy).is_err());
    assert!(
        parse_oci_reference(&format!("ghcr.io:5000/org/skills@sha256:{hex}"), &policy).is_err()
    );
    let parsed = parse_oci_reference(&format!("ghcr.io/org/skills:v1@sha256:{hex}"), &policy)
        .expect("explicit host + digest pin should parse");
    assert_eq!(parsed.host, "ghcr.io");
    assert_eq!(parsed.port, 443);
    assert_eq!(parsed.repository, "org/skills");
    assert_eq!(parsed.digest, format!("sha256:{hex}"));

    // Case-insensitive Bearer scheme + quote-aware comma-containing scope.
    let challenge = r#"BEARER realm="https://auth.example.com/token",service="reg.example.com",scope="repository:org/skills:pull,push""#;
    let token_url = parse_bearer_challenge(challenge, &policy).unwrap();
    let pairs: std::collections::BTreeMap<_, _> = token_url.query_pairs().collect();
    assert_eq!(
        pairs.get("service").map(AsRef::as_ref),
        Some("reg.example.com")
    );
    assert_eq!(
        pairs.get("scope").map(AsRef::as_ref),
        Some("repository:org/skills:pull,push")
    );
}

#[test]
fn definition_enforces_kind_placement_plugin_and_resolve_target_rules() {
    let policy = RemoteAssetFetchPolicy::default();
    let mut def = SkillDefinition::new_skill(
        "review",
        "Review",
        SkillSource::Inline {
            content: "# Review".into(),
        },
        true,
    );
    assert!(ensure_definition(&def, &policy).is_ok());
    assert_eq!(resolve_target(&def, "SKILL.md"), "review/SKILL.md");
    assert_eq!(resolve_target(&def, "helper.md"), "review/helper.md");
    def.target = Some("SKILL.md".into());
    assert_eq!(resolve_target(&def, "SKILL.md"), "SKILL.md");
    assert_eq!(resolve_target(&def, "helper.md"), "helper.md");
    def.target = Some("my-SKILL.md".into());
    assert_eq!(resolve_target(&def, "SKILL.md"), "my-SKILL.md/SKILL.md");
    assert_eq!(resolve_target(&def, "helper.md"), "my-SKILL.md/helper.md");
    def.target = Some("custom/SKILL.md".into());
    assert_eq!(resolve_target(&def, "SKILL.md"), "custom/SKILL.md");
    assert_eq!(resolve_target(&def, "helper.md"), "custom/helper.md");

    def.id = "../review".into();
    assert!(ensure_definition(&def, &policy).is_err());

    let mut plugin = SkillDefinition {
        id: "lint-plugin".into(),
        name: "Lint plugin".into(),
        source: SkillSource::Url {
            url: "https://example.com/lint.js".into(),
        },
        enabled: true,
        kind: AssetKind::Plugin,
        placement: AssetPlacement::Home,
        target: Some("plugins/lint.js".into()),
        refresh_policy: AssetRefreshPolicy::OnAttach,
        credential_id: None,
        expected_sha256: None,
        is_approved: false,
    };
    assert!(ensure_definition(&plugin, &policy).is_err());
    plugin.is_approved = true;
    assert!(ensure_definition(&plugin, &policy).is_err());
    plugin.expected_sha256 = Some("b".repeat(64));
    assert!(ensure_definition(&plugin, &policy).is_ok());
    plugin.placement = AssetPlacement::Harness;
    assert!(ensure_definition(&plugin, &policy).is_err());
}

#[test]
fn git_and_generic_archive_extraction_handles_directory_entries_and_rejects_links() {
    let git_archive = build_tar_gz_with_dirs(
        &[
            "repo/",
            "repo/review/",
            "repo/review/scripts/",
            "repo/other/",
        ],
        &[
            ("repo/review/SKILL.md", b"# Review"),
            ("repo/review/scripts/check.sh", b"echo check"),
            ("repo/other/private.txt", b"excluded"),
        ],
        false,
    );
    let git_opts = ExtractOptions {
        strip_top_dir: true,
        require_skill_md: true,
        single_file_key: "SKILL.md".into(),
    };
    let files = extract_gzip(&git_archive, "review", &git_opts).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files["SKILL.md"], b"# Review");
    assert_eq!(files["scripts/check.sh"], b"echo check");

    let symlink_archive = build_tar_gz(&[("repo/review/SKILL.md", b"# Review")], true);
    assert!(extract_gzip(&symlink_archive, "review", &git_opts).is_err());

    // Generic Archive without wrapper directory + exact single-file binary extraction.
    let bin_bytes: &[u8] = &[0x00, 0x01, 0xfe, 0xff];
    let generic = build_tar_gz_with_dirs(
        &["bin/", "docs/"],
        &[("bin/tool.wasm", bin_bytes), ("docs/readme.md", b"hello")],
        false,
    );
    let single_opts = ExtractOptions {
        strip_top_dir: false,
        require_skill_md: false,
        single_file_key: "tools/tool.wasm".into(),
    };
    let extracted = extract_gzip(&generic, "bin/tool.wasm", &single_opts).unwrap();
    assert_eq!(extracted.len(), 1);
    assert_eq!(extracted["tools/tool.wasm"], bin_bytes);
}

#[test]
fn archive_truncation_at_expansion_limit_is_rejected() {
    let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_size(8);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(&mut header, "repo/review/SKILL.md", &b"# Review"[..])
        .unwrap();
    let padding = 64 * 1024 * 1024 - 1536;
    let mut header = tar::Header::new_gnu();
    header.set_size(padding);
    header.set_mode(0o644);
    header.set_cksum();
    tar.append_data(
        &mut header,
        "repo/other/padding",
        std::io::Read::take(std::io::repeat(0), padding),
    )
    .unwrap();
    let archive = tar.into_inner().unwrap().finish().unwrap();
    let opts = ExtractOptions {
        strip_top_dir: true,
        require_skill_md: true,
        single_file_key: "SKILL.md".into(),
    };
    assert!(extract_gzip(&archive, "review", &opts).is_err());
}

#[tokio::test]
async fn oci_layer_media_types_enforce_strict_allowlists() {
    for rejected in [
        "application/vnd.oci.image.layer.v1.tar+zstd",
        "application/zip",
        "application/zstd",
        "application/vnd.oci.empty.v1+json",
        "application/x-unknown-binary",
    ] {
        let err = extract_layer(rejected, b"payload".to_vec(), "", "SKILL.md", true)
            .await
            .err()
            .unwrap();
        assert_eq!(err.code, "unsupported_media_type", "{rejected}");
    }
    let ok = extract_layer(
        "text/markdown; charset=utf-8",
        b"# Skill".to_vec(),
        "",
        "SKILL.md",
        true,
    )
    .await
    .unwrap();
    assert_eq!(ok["SKILL.md"], b"# Skill");
}

#[tokio::test]
async fn load_blob_accepts_uppercase_sha256_hex() {
    let store = gatehouse_store::Store::connect("sqlite::memory:")
        .await
        .unwrap();
    let files = [("SKILL.md".to_owned(), b"# Uppercase".to_vec())].into();
    let digests = store_blobs(&store, &files).await.unwrap();
    let upper = digests["SKILL.md"].sha256.to_ascii_uppercase();
    assert_eq!(
        load_blob(&store, &upper).await.unwrap().unwrap(),
        b"# Uppercase"
    );
}

#[allow(clippy::too_many_lines)]
#[tokio::test]
async fn fetch_denies_redirects_and_oversized_streams_and_pulls_git_archive_and_multilayer_oci() {
    let git_bytes = Arc::new(build_tar_gz_with_dirs(
        &["skills-main/", "skills-main/review/"],
        &[
            ("skills-main/review/SKILL.md", b"# Git Skill"),
            ("skills-main/review/helper.txt", b"helper"),
        ],
        false,
    ));
    let archive_bytes = Arc::new(build_tar_gz_with_dirs(
        &["sub/"],
        &[("SKILL.md", b"# Archive Skill")],
        false,
    ));
    let layer1 = Arc::new(build_tar_gz(&[("SKILL.md", b"# OCI Skill")], false));
    let layer2 = Arc::new(build_tar_gz(&[("extra/note.txt", b"layer-two")], false));
    let l1_digest = format!("sha256:{}", digest(&layer1));
    let l2_digest = format!("sha256:{}", digest(&layer2));
    let manifest_bytes = Arc::new(
        serde_json::to_vec(&serde_json::json!({
            "schemaVersion": 2,
            "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "layers": [
                {
                    "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
                    "digest": l1_digest,
                    "size": layer1.len(),
                },
                {
                    "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
                    "digest": l2_digest,
                    "size": layer2.len(),
                }
            ]
        }))
        .unwrap(),
    );
    let manifest_hex = digest(&manifest_bytes);
    let manifest_digest = format!("sha256:{manifest_hex}");
    let oversized = Arc::new(vec![b'x'; MAX_ASSET_BYTES + 1]);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let base = format!("http://{addr}");

    let g_clone = Arc::clone(&git_bytes);
    let a_clone = Arc::clone(&archive_bytes);
    let m_clone = Arc::clone(&manifest_bytes);
    let l1_clone = Arc::clone(&layer1);
    let l2_clone = Arc::clone(&layer2);
    let o_clone = Arc::clone(&oversized);
    let manifest_path = format!("/v2/org/skills/manifests/{manifest_digest}");
    let blob1_path = format!("/v2/org/skills/blobs/{l1_digest}");
    let blob2_path = format!("/v2/org/skills/blobs/{l2_digest}");
    let token_realm = format!("{base}/token");
    let app = Router::new()
        .route(
            "/redirect",
            get(|| async { (StatusCode::FOUND, [("location", "http://127.0.0.1/x")]) }),
        )
        .route("/huge", get(move || async move { (*o_clone).clone() }))
        .route(
            "/team/skills/archive/main.tar.gz",
            get(move || async move { (*g_clone).clone() }),
        )
        .route("/bundle.tar.gz", get(move || async move { (*a_clone).clone() }))
        .route("/token", get(|| async { r#"{"token":"exchanged-token"}"# }))
        .route(
            &manifest_path,
            get(move |headers: axum::http::HeaderMap| {
                let realm = token_realm.clone();
                let manifest = Arc::clone(&m_clone);
                async move {
                    if headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer exchanged-token")
                    {
                        (StatusCode::OK, axum::http::HeaderMap::new(), (*manifest).clone())
                    } else {
                        let mut out = axum::http::HeaderMap::new();
                        out.insert(
                            axum::http::header::WWW_AUTHENTICATE,
                            format!(r#"Bearer realm="{realm}",service="reg",scope="repository:org/skills:pull,push""#)
                                .parse()
                                .unwrap(),
                        );
                        (StatusCode::UNAUTHORIZED, out, Vec::new())
                    }
                }
            }),
        )
        .route(
            &blob1_path,
            get(move |headers: axum::http::HeaderMap| {
                let layer = Arc::clone(&l1_clone);
                async move {
                    if headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer exchanged-token")
                    {
                        (StatusCode::OK, (*layer).clone())
                    } else {
                        (StatusCode::UNAUTHORIZED, Vec::new())
                    }
                }
            }),
        )
        .route(
            &blob2_path,
            get(move |headers: axum::http::HeaderMap| {
                let layer = Arc::clone(&l2_clone);
                async move {
                    if headers.get("authorization").and_then(|v| v.to_str().ok())
                        == Some("Bearer exchanged-token")
                    {
                        (StatusCode::OK, (*layer).clone())
                    } else {
                        (StatusCode::UNAUTHORIZED, Vec::new())
                    }
                }
            }),
        );
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let mut policy = RemoteAssetFetchPolicy::for_local_http_test();
    policy
        .allowed_git_hosts
        .insert(addr.to_string(), GitHostKind::ForgejoGitea);
    let timeout = std::time::Duration::from_secs(5);

    let redir_def = SkillDefinition::new_skill(
        "redir",
        "Redir",
        SkillSource::Url {
            url: format!("{base}/redirect"),
        },
        true,
    );
    assert_eq!(
        fetch_source(&policy, &redir_def, None, timeout)
            .await
            .err()
            .unwrap()
            .code,
        "redirect_denied"
    );

    let huge_def = SkillDefinition::new_skill(
        "huge",
        "Huge",
        SkillSource::Url {
            url: format!("{base}/huge"),
        },
        true,
    );
    assert_eq!(
        fetch_source(&policy, &huge_def, None, timeout)
            .await
            .err()
            .unwrap()
            .code,
        "size_limit"
    );

    // End-to-end Git archive fetch with directory entries.
    let git_def = SkillDefinition::new_skill(
        "git-skill",
        "Git Skill",
        SkillSource::Git {
            repository: format!("{base}/team/skills.git"),
            revision: "main".into(),
            path: "review/SKILL.md".into(),
        },
        true,
    );
    let fetched = fetch_source(&policy, &git_def, None, timeout)
        .await
        .unwrap();
    assert_eq!(fetched.files["SKILL.md"], b"# Git Skill");
    assert_eq!(fetched.files["helper.txt"], b"helper");
    assert_eq!(fetched.resolved_revision.as_deref(), Some("main"));

    let arch_def = SkillDefinition::new_skill(
        "arch",
        "Arch",
        SkillSource::Archive {
            url: format!("{base}/bundle.tar.gz"),
            path: String::new(),
        },
        true,
    );
    let fetched = fetch_source(&policy, &arch_def, None, timeout)
        .await
        .unwrap();
    assert_eq!(fetched.files["SKILL.md"], b"# Archive Skill");

    // Multi-layer digest-pinned OCI pull with 401 Bearer token exchange and comma scope.
    let oci_def = SkillDefinition::new_skill(
        "oci-skill",
        "OCI Skill",
        SkillSource::Oci {
            reference: format!("{addr}/org/skills@sha256:{manifest_hex}"),
            path: String::new(),
        },
        true,
    );
    let fetched = fetch_source(&policy, &oci_def, None, timeout)
        .await
        .unwrap();
    assert_eq!(fetched.files["SKILL.md"], b"# OCI Skill");
    assert_eq!(fetched.files["extra/note.txt"], b"layer-two");
    assert_eq!(
        fetched.resolved_revision.as_deref(),
        Some(manifest_digest.as_str())
    );

    server.abort();
}

#[tokio::test]
async fn https_self_signed_cert_fails_without_ca_and_succeeds_with_extra_ca_pem() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let ca_params = {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params
    };
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let ca = rcgen::CertifiedIssuer::self_signed(ca_params, ca_key).unwrap();
    let server_key = rcgen::KeyPair::generate().unwrap();
    let server_params = rcgen::CertificateParams::new(vec!["127.0.0.1".to_owned()]).unwrap();
    let server_cert = server_params.signed_by(&server_key, &ca).unwrap();

    let tls_config = rustls::ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(
            vec![server_cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(server_key.serialize_der().into()),
        )
        .unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(tls_config));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let task = tokio::spawn(async move {
        for _ in 0..2 {
            if let Ok((stream, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(stream).await {
                        use tokio::io::{AsyncReadExt, AsyncWriteExt};
                        let mut buf = [0u8; 1024];
                        let _ = tls.read(&mut buf).await;
                        let body = b"# TLS Skill";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = tls.write_all(resp.as_bytes()).await;
                        let _ = tls.write_all(body).await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        }
    });

    let def = SkillDefinition::new_skill(
        "tls-skill",
        "TLS Skill",
        SkillSource::Url {
            url: format!("https://{addr}/SKILL.md"),
        },
        true,
    );
    let mut untrusted_policy = RemoteAssetFetchPolicy::default();
    untrusted_policy
        .allowed_private_hosts
        .insert(addr.to_string());
    assert!(
        fetch_source(
            &untrusted_policy,
            &def,
            None,
            std::time::Duration::from_secs(5)
        )
        .await
        .is_err()
    );

    let mut trusted_policy = untrusted_policy;
    trusted_policy.extra_ca_pem = Some(ca.pem());
    let fetched = fetch_source(
        &trusted_policy,
        &def,
        None,
        std::time::Duration::from_secs(5),
    )
    .await
    .unwrap();
    assert_eq!(fetched.files["SKILL.md"], b"# TLS Skill");

    task.abort();
}
