use std::ffi::OsString;
use std::path::Path;
use std::time::Duration;

use orch_runtime::RuntimeError;
use tokio::fs;
use uuid::Uuid;

use crate::config::{LibvirtBackendConfig, ensure_clean_path};
use crate::image::media::{PreparedMedia, extract_pinned_sha256};
use crate::image::safety::ensure_file_sha256;
use crate::runner::CommandRunner;

const BLOB_FETCH_TIMEOUT: Duration = Duration::from_secs(600);
const DISK_OP_TIMEOUT: Duration = Duration::from_secs(300);
const SEED_TIMEOUT: Duration = Duration::from_secs(60);

pub(crate) struct VmDiskRequest<'a> {
    pub requested_blob: Option<&'a str>,
    pub base_disk_image: Option<&'a Path>,
    pub default_disk_blob: Option<&'a str>,
    pub domain_name: &'a str,
    pub domain_uuid: Uuid,
    pub session_dir: &'a Path,
    pub registry_config: Option<&'a Path>,
}

/// Prepare a private per-session qcow2 disk and non-secret cloud-init seed ISO.
pub(crate) async fn prepare_vm_disk(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    request: &VmDiskRequest<'_>,
) -> Result<PreparedMedia, RuntimeError> {
    let disk_path = request.session_dir.join("session.qcow2");
    if let Some(blob_ref) = request.requested_blob.or(request.default_disk_blob) {
        prepare_from_oci_blob(
            config,
            runner,
            blob_ref,
            request.session_dir,
            &disk_path,
            request.registry_config,
        )
        .await?;
    } else if let Some(base) = request.base_disk_image {
        prepare_from_local_base(config, runner, base, &disk_path).await?;
    } else {
        return Err(RuntimeError::invalid(
            "libvirt.image_source",
            "VM disk mode requires a local base disk image or a pinned OCI disk blob",
        ));
    }

    let seed_iso_path = build_seed_iso(
        config,
        runner,
        request.domain_name,
        request.domain_uuid,
        request.session_dir,
    )
    .await?;
    Ok(PreparedMedia {
        disk_path,
        seed_iso_path: Some(seed_iso_path),
    })
}

async fn prepare_from_oci_blob(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    blob_ref: &str,
    session_dir: &Path,
    disk_path: &Path,
    registry_config: Option<&Path>,
) -> Result<(), RuntimeError> {
    let expected_digest = extract_pinned_sha256(blob_ref, "container_image")?.to_owned();
    let raw_path = session_dir.join("base.raw");
    let mut fetch_args = vec![OsString::from("blob"), OsString::from("fetch")];
    if let Some(auth_config) = registry_config {
        fetch_args.push(OsString::from("--registry-config"));
        fetch_args.push(auth_config.as_os_str().to_owned());
    }
    fetch_args.push(OsString::from("--output"));
    fetch_args.push(raw_path.as_os_str().to_owned());
    fetch_args.push(OsString::from(blob_ref));

    let fetch_out = runner
        .run(
            &config.tools.oci_tool,
            &fetch_args,
            None,
            BLOB_FETCH_TIMEOUT,
        )
        .await?;
    if !fetch_out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to fetch OCI raw VM disk blob".to_owned(),
        ));
    }

    let metadata = fs::metadata(&raw_path)
        .await
        .map_err(|error| RuntimeError::io("inspect fetched OCI disk blob", error))?;
    if metadata.len() > config.defaults.disk_bytes {
        let _ = fs::remove_file(&raw_path).await;
        return Err(RuntimeError::Backend(
            "fetched OCI raw VM disk blob exceeds configured disk_bytes limit".to_owned(),
        ));
    }
    let raw_verify = raw_path.clone();
    let verify_result =
        tokio::task::spawn_blocking(move || ensure_file_sha256(&raw_verify, &expected_digest))
            .await
            .map_err(|_| RuntimeError::Backend("OCI disk verification task failed".to_owned()))?;
    if let Err(error) = verify_result {
        let _ = fs::remove_file(&raw_path).await;
        return Err(error);
    }

    // Force raw input format so a downloaded QCOW header can never reference a host backing file.
    let convert_args = vec![
        OsString::from("convert"),
        OsString::from("-f"),
        OsString::from("raw"),
        OsString::from("-O"),
        OsString::from("qcow2"),
        raw_path.as_os_str().to_owned(),
        disk_path.as_os_str().to_owned(),
    ];
    let convert_out = runner
        .run(&config.tools.qemu_img, &convert_args, None, DISK_OP_TIMEOUT)
        .await?;
    let _ = fs::remove_file(&raw_path).await;
    if !convert_out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to convert OCI raw disk blob into qcow2".to_owned(),
        ));
    }
    Ok(())
}

async fn prepare_from_local_base(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    base_path: &Path,
    disk_path: &Path,
) -> Result<(), RuntimeError> {
    ensure_clean_path(base_path, "libvirt.base_disk_image")?;
    let base_text = base_path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("libvirt.base_disk_image", "must be valid UTF-8"))?;
    if base_text.contains([',', '\r', '\n', '\0']) {
        return Err(RuntimeError::invalid(
            "libvirt.base_disk_image",
            "contains characters unsupported by qemu-img backing syntax",
        ));
    }
    let backing_format = match base_path.extension().and_then(|ext| ext.to_str()) {
        Some("qcow2" | "qcow") => "qcow2",
        _ => "raw",
    };
    let create_args = vec![
        OsString::from("create"),
        OsString::from("-f"),
        OsString::from("qcow2"),
        OsString::from("-F"),
        OsString::from(backing_format),
        OsString::from("-b"),
        base_path.as_os_str().to_owned(),
        disk_path.as_os_str().to_owned(),
        OsString::from(config.defaults.disk_bytes.to_string()),
    ];
    let out = runner
        .run(&config.tools.qemu_img, &create_args, None, DISK_OP_TIMEOUT)
        .await?;
    if !out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to create private qcow2 disk overlay".to_owned(),
        ));
    }
    Ok(())
}

async fn build_seed_iso(
    config: &LibvirtBackendConfig,
    runner: &dyn CommandRunner,
    domain_name: &str,
    domain_uuid: Uuid,
    session_dir: &Path,
) -> Result<std::path::PathBuf, RuntimeError> {
    // Cloud-init seed carries only non-secret identity metadata; secrets travel over the supervisor channel.
    let user_data_path = session_dir.join("user-data");
    let meta_data_path = session_dir.join("meta-data");
    let seed_iso_path = session_dir.join("seed.iso");
    let user_data = format!(
        "#cloud-config\nhostname: {domain_name}\nwrite_files:\n  - path: /etc/gatehouse-vm.json\n    permissions: '0644'\n    content: |\n      {{\"domain_name\":\"{domain_name}\",\"domain_uuid\":\"{domain_uuid}\",\"image_mode\":\"vm_disk\"}}\n"
    );
    let meta_data = format!("instance-id: {domain_uuid}\nlocal-hostname: {domain_name}\n");
    fs::write(&user_data_path, user_data)
        .await
        .map_err(|error| RuntimeError::io("write cloud-init user-data", error))?;
    fs::write(&meta_data_path, meta_data)
        .await
        .map_err(|error| RuntimeError::io("write cloud-init meta-data", error))?;

    let seed_args = vec![
        OsString::from("seed.iso"),
        OsString::from("user-data"),
        OsString::from("meta-data"),
    ];
    let result = runner
        .run(
            &config.tools.seed_tool,
            &seed_args,
            Some(session_dir),
            SEED_TIMEOUT,
        )
        .await;
    let _ = fs::remove_file(&user_data_path).await;
    let _ = fs::remove_file(&meta_data_path).await;
    let out = result?;
    if !out.is_success() {
        return Err(RuntimeError::Backend(
            "failed to create cloud-init seed ISO".to_owned(),
        ));
    }
    Ok(seed_iso_path)
}
