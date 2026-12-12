use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use orch_runtime::RuntimeError;
use serde_json::json;
use tokio::fs;
use uuid::Uuid;

use crate::config::LibvirtBackendConfig;
use crate::image::extract::ExtractionBudget;
use crate::image::layout::unpack_oci_layout;
use crate::image::media::{PreparedMedia, extract_pinned_sha256};
use crate::image::safety::{ensure_no_symlink_ancestors, remove_existing};
use crate::runner::CommandRunner;

const OCI_PULL_TIMEOUT: Duration = Duration::from_secs(600);
const DISK_BUILD_TIMEOUT: Duration = Duration::from_secs(300);

pub(crate) struct OciRootfsRequest<'a> {
    pub image_ref: &'a str,
    pub domain_name: &'a str,
    pub domain_uuid: Uuid,
    pub session_dir: &'a Path,
    pub registry_config: Option<&'a Path>,
}

/// Stage a digest-pinned OCI container image into an OCI layout and build a private qcow2 rootfs.
pub(crate) async fn prepare_oci_rootfs(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    request: &OciRootfsRequest<'_>,
) -> Result<PreparedMedia, RuntimeError> {
    let expected_digest = extract_pinned_sha256(request.image_ref, "container_image")?.to_owned();

    let oci_dir = request.session_dir.join("oci-bundle");
    let rootfs_dir = request.session_dir.join("rootfs");
    create_private_dir(&oci_dir).await?;
    create_private_dir(&rootfs_dir).await?;

    let mut copy_args = vec![OsString::from("copy")];
    if let Some(auth_config) = request.registry_config {
        copy_args.push(OsString::from("--registry-config"));
        copy_args.push(auth_config.as_os_str().to_owned());
    }
    copy_args.push(OsString::from(request.image_ref));
    copy_args.push(OsString::from("--to-oci-layout"));
    copy_args.push(oci_dir.as_os_str().to_owned());

    let copy_out = runner
        .run(&config.tools.oci_tool, &copy_args, None, OCI_PULL_TIMEOUT)
        .await?;
    if !copy_out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to copy digest-pinned OCI container image to layout".to_owned(),
        ));
    }

    let disk_bytes = config.defaults.disk_bytes;
    let oci_dir_clone = oci_dir.clone();
    let rootfs_dir_clone = rootfs_dir.clone();
    let bootstrap_json = json!({
        "domain_name": request.domain_name,
        "domain_uuid": request.domain_uuid.to_string(),
        "image_mode": "oci_container",
        "image_ref": request.image_ref,
    })
    .to_string();
    tokio::task::spawn_blocking(move || -> Result<(), RuntimeError> {
        let mut budget = ExtractionBudget::new(disk_bytes);
        unpack_oci_layout(
            &oci_dir_clone,
            &expected_digest,
            &rootfs_dir_clone,
            &mut budget,
        )?;
        // Never follow a guest `etc` symlink on the host when writing VM identity metadata.
        ensure_no_symlink_ancestors(&rootfs_dir_clone, Path::new("etc"), true)?;
        let meta_path = rootfs_dir_clone.join("etc/gatehouse-vm.json");
        if meta_path.symlink_metadata().is_ok() {
            remove_existing(&meta_path)?;
        }
        std::fs::write(&meta_path, bootstrap_json)
            .map_err(|error| RuntimeError::io("write guest VM metadata", error))
    })
    .await
    .map_err(|_| RuntimeError::Backend("OCI layer extraction task failed".to_owned()))??;

    let ext4_path = request.session_dir.join("rootfs.ext4");
    let qcow2_path = request.session_dir.join("session.qcow2");
    build_rootfs_qcow2(
        config,
        runner,
        &rootfs_dir,
        &ext4_path,
        &qcow2_path,
        disk_bytes,
    )
    .await?;

    let _ = fs::remove_file(&ext4_path).await;
    let _ = fs::remove_dir_all(&rootfs_dir).await;
    let _ = fs::remove_dir_all(&oci_dir).await;

    Ok(PreparedMedia {
        disk_path: qcow2_path,
        seed_iso_path: None,
    })
}

async fn build_rootfs_qcow2(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    rootfs_dir: &Path,
    ext4_path: &Path,
    qcow2_path: &Path,
    disk_bytes: u64,
) -> Result<(), RuntimeError> {
    let size_kib = (disk_bytes / 1024).max(65_536);
    let mkfs_args = vec![
        OsString::from("-d"),
        rootfs_dir.as_os_str().to_owned(),
        OsString::from("-F"),
        ext4_path.as_os_str().to_owned(),
        OsString::from(format!("{size_kib}K")),
    ];
    let mkfs_out = runner
        .run(
            &config.tools.mkfs_ext4,
            &mkfs_args,
            None,
            DISK_BUILD_TIMEOUT,
        )
        .await?;
    if !mkfs_out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to build ext4 rootfs image from OCI container layers".to_owned(),
        ));
    }

    let convert_args = vec![
        OsString::from("convert"),
        OsString::from("-f"),
        OsString::from("raw"),
        OsString::from("-O"),
        OsString::from("qcow2"),
        ext4_path.as_os_str().to_owned(),
        qcow2_path.as_os_str().to_owned(),
    ];
    let convert_out = runner
        .run(
            &config.tools.qemu_img,
            &convert_args,
            None,
            DISK_BUILD_TIMEOUT,
        )
        .await?;
    if !convert_out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to convert OCI ext4 rootfs into qcow2 disk".to_owned(),
        ));
    }
    Ok(())
}

async fn create_private_dir(path: &Path) -> Result<(), RuntimeError> {
    let mut builder = fs::DirBuilder::new();
    builder.mode(0o700);
    builder
        .create(path)
        .await
        .map_err(|error| RuntimeError::io("create private OCI staging directory", error))
}
