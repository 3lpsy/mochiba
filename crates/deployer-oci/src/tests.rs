use std::fs;
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use deployer::{Bootstrap, DeployError};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde_json::json;
use sha2::{Digest, Sha256};
use tar::{Builder, EntryType, Header};
use tempfile::tempdir;

use crate::{
    DEFAULT_MAX_ENTRIES, ExtractionBudget, OciBootstrapSpec, OciTools, copy_and_verify_regular,
    ensure_no_symlink_ancestors, ensure_symlink_contained, extract_layers, fetch_verified_blob,
    prepare_oci_ext4, resolve_layers_for_arch, sanitize_relative_path, verify_regular_file,
};

fn write_blob(layout: &Path, bytes: &[u8]) -> (String, u64) {
    let hex = hex::encode(Sha256::digest(bytes));
    let blobs = layout.join("blobs").join("sha256");
    fs::create_dir_all(&blobs).unwrap();
    fs::write(blobs.join(&hex), bytes).unwrap();
    (hex, bytes.len() as u64)
}

fn build_tar(build: impl FnOnce(&mut Builder<Vec<u8>>)) -> Vec<u8> {
    let mut builder = Builder::new(Vec::new());
    build(&mut builder);
    builder.into_inner().unwrap()
}

fn gzip_bytes(raw: &[u8]) -> Vec<u8> {
    let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
    enc.write_all(raw).unwrap();
    enc.finish().unwrap()
}

fn append_file(builder: &mut Builder<Vec<u8>>, path: &str, data: &[u8], mode: u32) {
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Regular);
    header.set_size(data.len() as u64);
    header.set_mode(mode);
    header.set_cksum();
    builder.append_data(&mut header, path, data).unwrap();
}

fn append_symlink(builder: &mut Builder<Vec<u8>>, path: &str, target: &str) {
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Symlink);
    header.set_size(0);
    header.set_mode(0o777);
    header.set_cksum();
    builder.append_link(&mut header, path, target).unwrap();
}

fn append_hardlink(builder: &mut Builder<Vec<u8>>, path: &str, target: &str) {
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Link);
    header.set_size(0);
    header.set_mode(0o644);
    header.set_cksum();
    builder.append_link(&mut header, path, target).unwrap();
}

fn make_single_manifest_layout(layout: &Path, layer_blobs: &[Vec<u8>]) -> String {
    let mut layer_descs = Vec::new();
    for bytes in layer_blobs {
        let (hex, size) = write_blob(layout, bytes);
        layer_descs.push(json!({
            "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
            "digest": format!("sha256:{hex}"),
            "size": size
        }));
    }
    let manifest_bytes = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "layers": layer_descs
    }))
    .unwrap();
    let (manifest_hex, manifest_size) = write_blob(layout, &manifest_bytes);
    let index_bytes = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "manifests": [{
            "mediaType": "application/vnd.oci.image.manifest.v1+json",
            "digest": format!("sha256:{manifest_hex}"),
            "size": manifest_size
        }]
    }))
    .unwrap();
    fs::write(layout.join("index.json"), index_bytes).unwrap();
    format!("registry.example.invalid/gatehouse/worker@sha256:{manifest_hex}")
}

fn write_exec_script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn sanitize_relative_path_rejects_traversal_absolute_nul_and_windows_prefixes() {
    assert_eq!(
        sanitize_relative_path(Path::new("./etc/hosts")).unwrap(),
        PathBuf::from("etc/hosts")
    );
    assert_eq!(
        sanitize_relative_path(Path::new(".")).unwrap(),
        PathBuf::new()
    );

    for bad in [
        "/etc/passwd",
        "../escape",
        "a/../../escape",
        "C:\\Windows\\win.ini",
        "c:/boot.ini",
        "dir\\file",
    ] {
        assert!(
            matches!(
                sanitize_relative_path(Path::new(bad)),
                Err(DeployError::Invalid)
            ),
            "expected rejection for {bad:?}"
        );
    }
    let nul_path = Path::new(std::ffi::OsStr::new("etc/\0evil"));
    assert!(matches!(
        sanitize_relative_path(nul_path),
        Err(DeployError::Invalid)
    ));
}

#[test]
fn symlink_containment_allows_in_root_and_rejects_escape() {
    assert!(
        ensure_symlink_contained(Path::new("usr/bin/sh"), Path::new("../../bin/busybox")).is_ok()
    );
    assert!(ensure_symlink_contained(Path::new("bin/sh"), Path::new("/bin/busybox")).is_ok());
    assert!(ensure_symlink_contained(Path::new("a/b/c"), Path::new("../d")).is_ok());

    for (link, target) in [
        ("usr/bin/sh", "../../../etc/passwd"),
        ("bin/sh", "/../etc/shadow"),
        ("top", "../outside"),
        ("a/b", ""),
    ] {
        assert!(
            matches!(
                ensure_symlink_contained(Path::new(link), Path::new(target)),
                Err(DeployError::Invalid)
            ),
            "expected escape rejection for {link} -> {target}"
        );
    }
}

#[test]
fn extract_layers_handles_gzip_whiteouts_mode_stripping_and_hardlinks() {
    let dir = tempdir().unwrap();
    let layout = dir.path().join("layout");
    let rootfs = dir.path().join("rootfs");
    fs::create_dir_all(&rootfs).unwrap();

    let base_layer = gzip_bytes(&build_tar(|b| {
        append_file(b, "usr/bin/suid-tool", b"bin", 0o4755);
        append_file(b, "etc/old.conf", b"old", 0o644);
        append_file(b, "opt/dir/a.txt", b"a", 0o644);
        append_file(b, "opt/dir/b.txt", b"b", 0o644);
        append_hardlink(b, "usr/bin/hard-alias", "usr/bin/suid-tool");
    }));
    let upper_layer = build_tar(|b| {
        append_file(b, "etc/.wh.old.conf", b"", 0o644);
        append_file(b, "opt/dir/.wh..wh..opq", b"", 0o644);
        append_file(b, "opt/dir/new.txt", b"new", 0o644);
        append_symlink(b, "bin/sh", "/usr/bin/suid-tool");
    });

    let image_ref = make_single_manifest_layout(&layout, &[base_layer, upper_layer]);
    let layers = resolve_layers_for_arch(&layout, &image_ref, "amd64").unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024, DEFAULT_MAX_ENTRIES);
    extract_layers(&layers, &rootfs, &mut budget).unwrap();

    let mode = fs::symlink_metadata(rootfs.join("usr/bin/suid-tool"))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777;
    assert_eq!(mode, 0o0755, "setuid bit must be stripped");
    assert_eq!(fs::read(rootfs.join("usr/bin/hard-alias")).unwrap(), b"bin");
    assert!(!rootfs.join("etc/old.conf").exists());
    assert!(!rootfs.join("opt/dir/a.txt").exists());
    assert!(!rootfs.join("opt/dir/b.txt").exists());
    assert_eq!(fs::read(rootfs.join("opt/dir/new.txt")).unwrap(), b"new");
    assert!(
        fs::symlink_metadata(rootfs.join("bin/sh"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn extract_layers_rejects_fifo_escaping_symlink_and_budget_overflow() {
    let dir = tempdir().unwrap();

    // FIFO entry must be rejected.
    let fifo_layout = dir.path().join("fifo-layout");
    let fifo_rootfs = dir.path().join("fifo-rootfs");
    fs::create_dir_all(&fifo_rootfs).unwrap();
    let fifo_layer = build_tar(|b| {
        let mut h = Header::new_gnu();
        h.set_entry_type(EntryType::Fifo);
        h.set_size(0);
        h.set_mode(0o644);
        h.set_cksum();
        b.append_data(&mut h, "tmp/pipe", &[][..]).unwrap();
    });
    let fifo_ref = make_single_manifest_layout(&fifo_layout, &[fifo_layer]);
    let layers = resolve_layers_for_arch(&fifo_layout, &fifo_ref, "amd64").unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024, DEFAULT_MAX_ENTRIES);
    assert!(matches!(
        extract_layers(&layers, &fifo_rootfs, &mut budget),
        Err(DeployError::Invalid)
    ));

    // Escaping symlink must be rejected.
    let esc_layout = dir.path().join("esc-layout");
    let esc_rootfs = dir.path().join("esc-rootfs");
    fs::create_dir_all(&esc_rootfs).unwrap();
    let esc_layer = build_tar(|b| {
        append_symlink(b, "a/link", "../../outside");
    });
    let esc_ref = make_single_manifest_layout(&esc_layout, &[esc_layer]);
    let layers = resolve_layers_for_arch(&esc_layout, &esc_ref, "amd64").unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024, DEFAULT_MAX_ENTRIES);
    assert!(matches!(
        extract_layers(&layers, &esc_rootfs, &mut budget),
        Err(DeployError::Invalid)
    ));

    // Byte budget cap must be enforced.
    let cap_layout = dir.path().join("cap-layout");
    let cap_rootfs = dir.path().join("cap-rootfs");
    fs::create_dir_all(&cap_rootfs).unwrap();
    let cap_layer = build_tar(|b| {
        append_file(b, "big.bin", &[b'x'; 2048], 0o644);
    });
    let cap_ref = make_single_manifest_layout(&cap_layout, &[cap_layer]);
    let layers = resolve_layers_for_arch(&cap_layout, &cap_ref, "amd64").unwrap();
    let mut tiny_budget = ExtractionBudget::new(1024, DEFAULT_MAX_ENTRIES);
    assert!(matches!(
        extract_layers(&layers, &cap_rootfs, &mut tiny_budget),
        Err(DeployError::Invalid)
    ));

    // Entry budget cap must be enforced.
    let mut one_entry_budget = ExtractionBudget::new(1024 * 1024, 0);
    assert!(matches!(
        extract_layers(&layers, &cap_rootfs, &mut one_entry_budget),
        Err(DeployError::Invalid)
    ));
}

#[test]
fn multi_arch_index_resolves_target_platform_and_rejects_tampered_layer_digest() {
    let dir = tempdir().unwrap();
    let layout = dir.path().join("multi");

    let amd64_layer = build_tar(|b| append_file(b, "arch.txt", b"amd64", 0o644));
    let arm64_layer = build_tar(|b| append_file(b, "arch.txt", b"arm64", 0o644));
    let (amd_hex, amd_sz) = write_blob(&layout, &amd64_layer);
    let (arm_hex, arm_sz) = write_blob(&layout, &arm64_layer);

    let amd_manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar", "digest": format!("sha256:{amd_hex}"), "size": amd_sz}]
    }))
    .unwrap();
    let arm_manifest = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "layers": [{"mediaType": "application/vnd.oci.image.layer.v1.tar", "digest": format!("sha256:{arm_hex}"), "size": arm_sz}]
    }))
    .unwrap();
    let (amd_m_hex, amd_m_sz) = write_blob(&layout, &amd_manifest);
    let (arm_m_hex, arm_m_sz) = write_blob(&layout, &arm_manifest);

    let multi_index = serde_json::to_vec(&json!({
        "schemaVersion": 2,
        "manifests": [
            {"digest": format!("sha256:{amd_m_hex}"), "size": amd_m_sz, "platform": {"os": "linux", "architecture": "amd64"}},
            {"digest": format!("sha256:{arm_m_hex}"), "size": arm_m_sz, "platform": {"os": "linux", "architecture": "arm64", "variant": "v8"}}
        ]
    }))
    .unwrap();
    let (multi_hex, multi_sz) = write_blob(&layout, &multi_index);
    fs::write(
        layout.join("index.json"),
        serde_json::to_vec(&json!({
            "schemaVersion": 2,
            "manifests": [{"digest": format!("sha256:{multi_hex}"), "size": multi_sz}]
        }))
        .unwrap(),
    )
    .unwrap();

    let image_ref = format!("registry.example.invalid/gatehouse/worker@sha256:{multi_hex}");
    let arm_layers = resolve_layers_for_arch(&layout, &image_ref, "arm64").unwrap();
    assert_eq!(arm_layers[0].digest_hex, arm_hex);

    // Tamper with the layer blob contents while preserving its size.
    let mut tampered = arm64_layer.clone();
    tampered[0] ^= 0xff;
    fs::write(&arm_layers[0].blob_path, tampered).unwrap();
    let rootfs = dir.path().join("rootfs");
    fs::create_dir_all(&rootfs).unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024, DEFAULT_MAX_ENTRIES);
    assert!(matches!(
        extract_layers(&arm_layers, &rootfs, &mut budget),
        Err(DeployError::Invalid)
    ));
}

#[test]
fn copy_and_verify_regular_refuses_symlinks_digest_mismatch_and_oversize() {
    let dir = tempdir().unwrap();
    let src = dir.path().join("kernel.bin");
    let data = b"fake-kernel-image-bytes";
    fs::write(&src, data).unwrap();
    let digest = hex::encode(Sha256::digest(data));

    let link = dir.path().join("kernel-link.bin");
    symlink(&src, &link).unwrap();

    // O_NOFOLLOW must refuse symlinks on both verify and copy.
    assert!(matches!(
        verify_regular_file(&link, Some(&digest), 1024),
        Err(DeployError::Invalid)
    ));
    assert!(matches!(
        copy_and_verify_regular(&link, &dir.path().join("out1"), Some(&digest), 1024),
        Err(DeployError::Invalid)
    ));

    // Oversize rejected.
    assert!(matches!(
        copy_and_verify_regular(&src, &dir.path().join("out2"), Some(&digest), 4),
        Err(DeployError::Invalid)
    ));
    assert!(!dir.path().join("out2.partial").exists());

    // Digest mismatch rejected and partial deleted.
    let wrong = "0".repeat(64);
    assert!(matches!(
        copy_and_verify_regular(&src, &dir.path().join("out3"), Some(&wrong), 1024),
        Err(DeployError::Invalid)
    ));
    assert!(!dir.path().join("out3.partial").exists());

    // Valid copy succeeds with 0o600 permissions.
    let ok_dst = dir.path().join("out-ok");
    copy_and_verify_regular(&src, &ok_dst, Some(&digest), 1024).unwrap();
    assert_eq!(fs::read(&ok_dst).unwrap(), data);
    assert_eq!(
        fs::metadata(&ok_dst).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert!(verify_regular_file(&ok_dst, Some(&digest), 1024).is_ok());
}

#[test]
fn ensure_no_symlink_ancestors_detects_symlink_in_chain() {
    let dir = tempdir().unwrap();
    fs::create_dir_all(dir.path().join("var/lib")).unwrap();
    fs::create_dir_all(dir.path().join("real")).unwrap();
    symlink(dir.path().join("real"), dir.path().join("var/lib/mochiba")).unwrap();
    assert!(matches!(
        ensure_no_symlink_ancestors(dir.path(), Path::new("var/lib/mochiba/bootstrap")),
        Err(DeployError::Invalid)
    ));
}

#[tokio::test]
async fn prepare_oci_ext4_and_fetch_verified_blob_work_with_mock_tools() {
    let dir = tempdir().unwrap();
    let fixture_layout = dir.path().join("fixture-layout");
    let layer = gzip_bytes(&build_tar(|b| {
        append_file(b, "usr/bin/gatehouse", b"binary", 0o755);
    }));
    let image_ref = make_single_manifest_layout(&fixture_layout, &[layer]);

    // Mock oras supports both `copy ... --to-oci-layout <dir>` and `blob fetch --output <out> <ref>`.
    let blob_data = b"verified-raw-disk-blob";
    let blob_hex = hex::encode(Sha256::digest(blob_data));
    let blob_file = dir.path().join("blob.src");
    fs::write(&blob_file, blob_data).unwrap();

    let mock_oras = dir.path().join("mock-oras");
    write_exec_script(
        &mock_oras,
        &format!(
            "#!/bin/sh\nset -eu\nif [ \"$1\" = \"copy\" ]; then\n  cp -R '{}' \"$4\"\nelif [ \"$1\" = \"blob\" ]; then\n  cp '{}' \"$4\"\nelse\n  exit 1\nfi\n",
            fixture_layout.display(),
            blob_file.display()
        ),
    );

    // Mock mkfs.ext4 asserts bootstrap files & /gatehouse-worker-init exist with right perms.
    let mock_mkfs = dir.path().join("mock-mkfs");
    write_exec_script(
        &mock_mkfs,
        "#!/bin/sh\nset -eu\nROOTFS=\"\"\nDEST=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -d) ROOTFS=\"$2\"; shift 2 ;;\n    -L|-m|-E) shift 2 ;;\n    -q|-F) shift ;;\n    *) if [ -z \"$DEST\" ]; then DEST=\"$1\"; fi; shift ;;\n  esac\ndone\ntest -f \"$ROOTFS/gatehouse-worker-init\"\ntest -x \"$ROOTFS/gatehouse-worker-init\"\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/token\"\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/ca.pem\"\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/worker.toml\"\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/endpoint\"\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/machine-name\"\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/resolv.conf\"\ngrep -q 'nameserver 1.1.1.1' \"$ROOTFS/var/lib/mochiba/bootstrap/resolv.conf\"\nprintf 'EXT4OK' > \"$DEST\"\n",
    );

    let work_dir = dir.path().join("work");
    fs::create_dir_all(&work_dir).unwrap();
    let dest_ext4 = work_dir.join("rootfs.ext4");
    let bootstrap = Bootstrap {
        endpoint: "https://gatehouse.example.invalid".to_owned(),
        server_ca: "CA-PEM".to_owned(),
        token: "bootstrap-token-secret".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    };
    let spec = OciBootstrapSpec {
        machine_name: "mochiba-01950000-0000-7000-8000-000000000001",
        init_script: "#!/bin/sh\nexit 0\n",
        bootstrap: &bootstrap,
        dns_servers: &[Ipv4Addr::new(1, 1, 1, 1)],
    };
    let tools = OciTools {
        oras_bin: mock_oras.clone(),
        mkfs_ext4_bin: mock_mkfs,
    };

    prepare_oci_ext4(&image_ref, &work_dir, &dest_ext4, 256, &spec, &tools)
        .await
        .unwrap();
    assert_eq!(fs::read(&dest_ext4).unwrap(), b"EXT4OK");
    assert_eq!(
        fs::metadata(&dest_ext4).unwrap().permissions().mode() & 0o777,
        0o600
    );
    // Staging directory must be cleaned up after success.
    let remaining: Vec<_> = fs::read_dir(&work_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(remaining, vec!["rootfs.ext4"]);

    // Verified blob fetch succeeds on matching digest and rejects mismatch.
    let good_ref = format!("registry.example.invalid/gatehouse/disk@sha256:{blob_hex}");
    let raw_out = dir.path().join("disk.raw");
    fetch_verified_blob(&good_ref, &raw_out, 1024, &mock_oras)
        .await
        .unwrap();
    assert_eq!(fs::read(&raw_out).unwrap(), blob_data);

    let bad_ref = format!(
        "registry.example.invalid/gatehouse/disk@sha256:{}",
        "a".repeat(64)
    );
    let bad_out = dir.path().join("bad.raw");
    assert!(matches!(
        fetch_verified_blob(&bad_ref, &bad_out, 1024, &mock_oras).await,
        Err(DeployError::Invalid)
    ));
    assert!(!bad_out.exists());
    assert!(!dir.path().join("bad.raw.partial").exists());
}

fn append_dir(builder: &mut Builder<Vec<u8>>, path: &str, mode: u32) {
    let mut header = Header::new_gnu();
    header.set_entry_type(EntryType::Directory);
    header.set_size(0);
    header.set_mode(mode);
    header.set_cksum();
    builder.append_data(&mut header, path, &[][..]).unwrap();
}

#[test]
fn extract_layers_supports_multi_member_gzip_and_prunes_deferred_dir_modes() {
    let dir = tempdir().unwrap();
    let layout = dir.path().join("layout");
    let rootfs = dir.path().join("rootfs");
    fs::create_dir_all(&rootfs).unwrap();

    // Multi-member gzip stream (e.g. pigz-compressed layer).
    let raw_tar = build_tar(|b| {
        append_dir(b, "opt/locked", 0o555);
        append_dir(b, "opt/whited", 0o555);
        append_file(b, "opt/locked/a.txt", b"first", 0o644);
    });
    let split = raw_tar.len() / 2;
    let mut multi_gz = gzip_bytes(&raw_tar[..split]);
    multi_gz.extend_from_slice(&gzip_bytes(&raw_tar[split..]));

    // Upper layer restores 0o755 on opt/locked and replaces opt/whited via whiteout + 0o755.
    let upper_layer = build_tar(|b| {
        append_dir(b, "opt/locked", 0o755);
        append_file(b, "opt/.wh.whited", b"", 0o644);
        append_dir(b, "opt/whited", 0o755);
    });

    let image_ref = make_single_manifest_layout(&layout, &[multi_gz, upper_layer]);
    let layers = resolve_layers_for_arch(&layout, &image_ref, "amd64").unwrap();
    let mut budget = ExtractionBudget::new(1024 * 1024, DEFAULT_MAX_ENTRIES);
    extract_layers(&layers, &rootfs, &mut budget).unwrap();

    let locked_mode = fs::symlink_metadata(rootfs.join("opt/locked"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(locked_mode, 0o755);
    let whited_mode = fs::symlink_metadata(rootfs.join("opt/whited"))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(whited_mode, 0o755);
}

#[tokio::test]
async fn prepare_oci_ext4_handles_readonly_var_and_cleans_up_on_cancellation() {
    let dir = tempdir().unwrap();
    let fixture_layout = dir.path().join("fixture-layout");
    let layer = gzip_bytes(&build_tar(|b| {
        append_dir(b, "var", 0o555);
        append_dir(b, "var/lib", 0o555);
        append_file(b, "usr/bin/gatehouse", b"binary", 0o755);
    }));
    let image_ref = make_single_manifest_layout(&fixture_layout, &[layer]);

    let mock_oras = dir.path().join("mock-oras");
    write_exec_script(
        &mock_oras,
        &format!(
            "#!/bin/sh\nset -eu\ncp -R '{}' \"$4\"\n",
            fixture_layout.display()
        ),
    );

    // First verify read-only /var and /var/lib still allow bootstrap injection.
    let ok_mkfs = dir.path().join("ok-mkfs");
    write_exec_script(
        &ok_mkfs,
        "#!/bin/sh\nset -eu\nROOTFS=\"\"\nDEST=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -d) ROOTFS=\"$2\"; shift 2 ;;\n    -L|-m|-E) shift 2 ;;\n    -q|-F) shift ;;\n    *) if [ -z \"$DEST\" ]; then DEST=\"$1\"; fi; shift ;;\n  esac\ndone\ntest -f \"$ROOTFS/var/lib/mochiba/bootstrap/token\"\nprintf 'OK' > \"$DEST\"\n",
    );

    let work_dir = dir.path().join("work");
    fs::create_dir_all(&work_dir).unwrap();
    let dest_ext4 = work_dir.join("rootfs.ext4");
    let bootstrap = Bootstrap {
        endpoint: "https://gatehouse.example.invalid".to_owned(),
        server_ca: "CA-PEM".to_owned(),
        token: "bootstrap-token-secret".to_owned(),
        orchestrator_config: "[orchestrator]\nbackend = \"local\"\n".to_owned(),
    };
    let spec = OciBootstrapSpec {
        machine_name: "mochiba-01950000-0000-7000-8000-000000000002",
        init_script: "#!/bin/sh\nexit 0\n",
        bootstrap: &bootstrap,
        dns_servers: &[],
    };
    prepare_oci_ext4(
        &image_ref,
        &work_dir,
        &dest_ext4,
        256,
        &spec,
        &OciTools {
            oras_bin: mock_oras.clone(),
            mkfs_ext4_bin: ok_mkfs,
        },
    )
    .await
    .unwrap();
    assert_eq!(fs::read(&dest_ext4).unwrap(), b"OK");

    // Now simulate cancellation during a slow mkfs.ext4 and verify staging_dir + partial are removed.
    let marker = dir.path().join("mkfs-started");
    let slow_mkfs = dir.path().join("slow-mkfs");
    write_exec_script(
        &slow_mkfs,
        &format!(
            "#!/bin/sh\nset -eu\nDEST=\"\"\nwhile [ $# -gt 0 ]; do\n  case \"$1\" in\n    -d|-L|-m|-E) shift 2 ;;\n    -q|-F) shift ;;\n    *) if [ -z \"$DEST\" ]; then DEST=\"$1\"; fi; shift ;;\n  esac\ndone\nprintf 'PARTIAL' > \"$DEST\"\nprintf 'started' > '{}'\nsleep 30\n",
            marker.display()
        ),
    );
    let cancel_work = dir.path().join("cancel-work");
    fs::create_dir_all(&cancel_work).unwrap();
    let cancel_dest = cancel_work.join("cancelled.ext4");
    let cancel_tools = OciTools {
        oras_bin: mock_oras,
        mkfs_ext4_bin: slow_mkfs,
    };
    {
        let cancel_future = prepare_oci_ext4(
            &image_ref,
            &cancel_work,
            &cancel_dest,
            256,
            &spec,
            &cancel_tools,
        );
        tokio::pin!(cancel_future);
        let marker_wait = async {
            while !marker.exists() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            _ = &mut cancel_future => panic!("slow mkfs should not have finished"),
            () = marker_wait => {}
        }
    }
    let leftovers: Vec<_> = fs::read_dir(&cancel_work).unwrap().collect();
    assert!(
        leftovers.is_empty(),
        "staging dir and partial file must be cleaned up on cancellation"
    );
}
