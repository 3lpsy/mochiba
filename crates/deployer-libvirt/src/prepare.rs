use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use deployer::{Bootstrap, DeployError};
use deployer_oci::{OciBootstrapSpec, OciTools};
use tokio::fs;
use tokio::process::Command;
use uuid::Uuid;

use crate::{LibvirtConfig, domain};

const MAX_DISK_BLOB_BYTES: u64 = 65_536 * 1024 * 1024;
const MAX_KERNEL_BYTES: u64 = 512 * 1024 * 1024;
const IMAGE_STEP_TIMEOUT: Duration = Duration::from_secs(600);
const SEED_TIMEOUT: Duration = Duration::from_secs(60);
const VIRSH_CREATE_TIMEOUT: Duration = Duration::from_secs(30);
const WORKER_STATE_DIR: &str = "/var/lib/mochiba-worker";

pub(super) async fn prepare_and_start(
    config: &LibvirtConfig,
    id: Uuid,
    bootstrap: &Bootstrap,
    dir: &Path,
) -> Result<(), DeployError> {
    bootstrap.ensure_zero_secret()?;
    if config.is_oci_mode() {
        prepare_oci_disk(config, id, bootstrap, dir).await?;
    } else {
        prepare_blob_disk(config, id, bootstrap, dir).await?;
    }

    let xml_path = dir.join("domain.xml");
    let xml = domain::definition(config, id, dir)?;
    fs::write(&xml_path, xml)
        .await
        .map_err(|_| DeployError::Unavailable)?;

    run_command(
        config
            .virsh_command()
            .args([OsStr::new("create"), xml_path.as_os_str()]),
        VIRSH_CREATE_TIMEOUT,
    )
    .await
}

async fn prepare_blob_disk(
    config: &LibvirtConfig,
    id: Uuid,
    bootstrap: &Bootstrap,
    dir: &Path,
) -> Result<(), DeployError> {
    let disk_blob = config.disk_blob.as_deref().ok_or(DeployError::Invalid)?;
    let raw = dir.join("image.raw");
    deployer_oci::fetch_verified_blob(disk_blob, &raw, MAX_DISK_BLOB_BYTES, &config.tools.oras)
        .await?;

    // Force raw input: a downloaded QCOW header must never resolve a host backing file.
    let convert = run_command(
        Command::new(&config.tools.qemu_img)
            .args(["convert", "-f", "raw", "-O", "qcow2"])
            .arg(&raw)
            .arg(dir.join("worker.qcow2")),
        IMAGE_STEP_TIMEOUT,
    )
    .await;
    let _ = fs::remove_file(&raw).await;
    convert?;

    let user_data = dir.join("user-data");
    fs::write(&user_data, bootstrap.cloud_config(id)?)
        .await
        .map_err(|_| DeployError::Unavailable)?;
    fs::set_permissions(&user_data, std::fs::Permissions::from_mode(0o600))
        .await
        .map_err(|_| DeployError::Unavailable)?;
    fs::write(
        dir.join("meta-data"),
        format!(
            "instance-id: {id}\nlocal-hostname: {}\n",
            Bootstrap::machine_name(id)
        ),
    )
    .await
    .map_err(|_| DeployError::Unavailable)?;

    let seed = run_command(
        Command::new(&config.tools.cloud_localds)
            .current_dir(dir)
            .args(["seed.iso", "user-data", "meta-data"]),
        SEED_TIMEOUT,
    )
    .await;
    let _ = fs::remove_file(&user_data).await;
    seed
}

async fn prepare_oci_disk(
    config: &LibvirtConfig,
    id: Uuid,
    bootstrap: &Bootstrap,
    dir: &Path,
) -> Result<(), DeployError> {
    let image = config.image.as_deref().ok_or(DeployError::Invalid)?;
    let kernel_path = config.kernel_path.clone().ok_or(DeployError::Invalid)?;
    let kernel_sha256 = config.kernel_sha256.clone();
    let initrd_path = config.initrd_path.clone();

    tokio::task::spawn_blocking(move || {
        deployer_oci::verify_regular_file(
            &kernel_path,
            kernel_sha256.as_deref(),
            MAX_KERNEL_BYTES,
        )?;
        if let Some(initrd) = initrd_path {
            deployer_oci::verify_regular_file(&initrd, None, MAX_KERNEL_BYTES)?;
        }
        Ok::<(), DeployError>(())
    })
    .await
    .map_err(|_| DeployError::Unavailable)??;

    let machine_name = Bootstrap::machine_name(id);
    let init_script = bootstrap.oci_init_script(id, WORKER_STATE_DIR)?;
    let spec = OciBootstrapSpec {
        machine_name: &machine_name,
        init_script: &init_script,
        bootstrap,
        dns_servers: &[],
    };
    let tools = OciTools {
        oras_bin: config.tools.oras.clone(),
        mkfs_ext4_bin: config.tools.mkfs_ext4.clone(),
    };
    let rootfs_ext4 = dir.join("rootfs.ext4");
    deployer_oci::prepare_oci_ext4(
        image,
        dir,
        &rootfs_ext4,
        config.effective_disk_mib(),
        &spec,
        &tools,
    )
    .await?;

    let convert = run_command(
        Command::new(&config.tools.qemu_img)
            .args(["convert", "-f", "raw", "-O", "qcow2"])
            .arg(&rootfs_ext4)
            .arg(dir.join("worker.qcow2")),
        IMAGE_STEP_TIMEOUT,
    )
    .await;
    let _ = fs::remove_file(&rootfs_ext4).await;
    convert
}

pub(super) async fn run_command(
    command: &mut Command,
    deadline: Duration,
) -> Result<(), DeployError> {
    let status = tokio::time::timeout(
        deadline,
        command
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await
    .map_err(|_| DeployError::Unavailable)?
    .map_err(|_| DeployError::Unavailable)?;
    if status.success() {
        Ok(())
    } else {
        Err(DeployError::Unavailable)
    }
}
