use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use deployer_oci::{
    DEFAULT_MAX_ENTRIES, ExtractionBudget, apply_deferred_dir_modes, extract_tar_file,
    remove_dir_all_nofollow,
};
use orch_runtime::RuntimeError;
use tokio::process::Command;
use tokio::time::timeout;
use uuid::Uuid;

use super::init::write_oci_init_script;
use super::scratch::format_ext4_drive;

const OCI_STEP_TIMEOUT: Duration = Duration::from_secs(120);
const OCI_CLEANUP_TIMEOUT: Duration = Duration::from_secs(15);

/// Converts a digest-pinned OCI container image into a private ext4 rootfs drive image.
#[async_trait]
pub trait OciImageUnpacker: Send + Sync {
    async fn unpack_to_ext4(
        &self,
        image_ref: &str,
        destination: &Path,
        size_mib: u64,
    ) -> Result<(), RuntimeError>;
}

/// Default unpacker using container CLI export + `deployer-oci` hardened extraction + `mkfs.ext4`.
#[derive(Debug, Clone)]
pub struct SystemOciImageUnpacker {
    image_puller_bin: String,
    mkfs_ext4_bin: String,
    staging_root: Option<PathBuf>,
}

impl SystemOciImageUnpacker {
    pub fn new(image_puller_bin: impl Into<String>, mkfs_ext4_bin: impl Into<String>) -> Self {
        Self {
            image_puller_bin: image_puller_bin.into(),
            mkfs_ext4_bin: mkfs_ext4_bin.into(),
            staging_root: None,
        }
    }

    #[must_use]
    pub fn with_staging_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.staging_root = Some(root.into());
        self
    }
}

struct UnpackGuard {
    puller_bin: String,
    container_name: Option<String>,
    archive: PathBuf,
    staging: PathBuf,
}

impl Drop for UnpackGuard {
    fn drop(&mut self) {
        if let Some(name) = self.container_name.take() {
            let puller = self.puller_bin.clone();
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    let _ = remove_temp_container(&puller, &name).await;
                });
            }
        }
        let _ = fs::remove_file(&self.archive);
        let _ = remove_dir_all_nofollow(&self.staging);
    }
}

#[async_trait]
impl OciImageUnpacker for SystemOciImageUnpacker {
    async fn unpack_to_ext4(
        &self,
        image_ref: &str,
        destination: &Path,
        size_mib: u64,
    ) -> Result<(), RuntimeError> {
        orch_image_ref::ensure_digest_pinned(image_ref).map_err(|_| {
            RuntimeError::invalid("container_image", "must be pinned with an sha256 digest")
        })?;
        let work_root = resolve_work_root(destination, self.staging_root.as_deref())?;
        tokio::fs::create_dir_all(&work_root)
            .await
            .map_err(|error| RuntimeError::io("create OCI work directory", error))?;
        tokio::fs::set_permissions(&work_root, fs::Permissions::from_mode(0o700))
            .await
            .map_err(|error| RuntimeError::io("protect OCI work directory", error))?;

        let nonce = Uuid::now_v7().simple();
        let staging = work_root.join(format!(".oci-staging-{nonce}"));
        let archive = work_root.join(format!(".oci-export-{nonce}.tar"));
        let container_name = format!("gatehouse-fc-unpack-{nonce}");
        let archive_str = archive
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("oci.archive", "must be valid UTF-8"))?
            .to_owned();

        let mut guard = UnpackGuard {
            puller_bin: self.image_puller_bin.clone(),
            container_name: None,
            archive: archive.clone(),
            staging: staging.clone(),
        };

        tokio::fs::create_dir_all(&staging)
            .await
            .map_err(|error| RuntimeError::io("create OCI staging directory", error))?;
        tokio::fs::set_permissions(&staging, fs::Permissions::from_mode(0o700))
            .await
            .map_err(|error| RuntimeError::io("protect OCI staging directory", error))?;

        run_bounded_command(
            &self.image_puller_bin,
            &["create", "--name", &container_name, image_ref, "/bin/sh"],
            "create temporary OCI export container",
        )
        .await?;
        guard.container_name = Some(container_name.clone());

        run_bounded_command(
            &self.image_puller_bin,
            &["export", "--output", &archive_str, &container_name],
            "export OCI container rootfs",
        )
        .await?;

        let _ = remove_temp_container(&self.image_puller_bin, &container_name).await;
        guard.container_name = None;

        let max_bytes = size_mib.saturating_mul(1024 * 1024);
        let archive_owned = archive.clone();
        let staging_owned = staging.clone();
        tokio::task::spawn_blocking(move || {
            let mut budget = ExtractionBudget::new(max_bytes, DEFAULT_MAX_ENTRIES);
            let deferred =
                extract_tar_file(&archive_owned, &staging_owned, &mut budget).map_err(|_| {
                    RuntimeError::invalid("oci.archive", "OCI export failed hardened extraction")
                })?;
            write_oci_init_script(&staging_owned)?;
            apply_deferred_dir_modes(deferred).map_err(|_| {
                RuntimeError::Backend("failed to apply OCI directory permissions".to_owned())
            })
        })
        .await
        .map_err(|error| {
            RuntimeError::Backend(format!("OCI extraction worker failed: {error}"))
        })??;

        format_ext4_drive(
            &self.mkfs_ext4_bin,
            destination,
            size_mib,
            "rootfs",
            Some(&staging),
        )
        .await
    }
}

pub(crate) fn resolve_work_root(
    destination: &Path,
    staging_root: Option<&Path>,
) -> Result<PathBuf, RuntimeError> {
    if let Some(root) = staging_root {
        return Ok(root.to_path_buf());
    }
    let parent = destination.parent().ok_or_else(|| {
        RuntimeError::invalid("firecracker.rootfs", "destination must have a parent dir")
    })?;
    // In jailer layout (`<artifact>/root/resources/rootfs.ext4`), stay outside chroot `root/`.
    if parent.file_name().and_then(|n| n.to_str()) == Some("resources")
        && let Some(grandparent) = parent.parent()
    {
        if grandparent.file_name().and_then(|n| n.to_str()) == Some("root")
            && let Some(artifact_dir) = grandparent.parent()
        {
            return Ok(artifact_dir.to_path_buf());
        }
        return Ok(grandparent.to_path_buf());
    }
    Ok(parent.to_path_buf())
}

async fn run_bounded_command(
    program: &str,
    args: &[&str],
    operation: &'static str,
) -> Result<(), RuntimeError> {
    let output = timeout(
        OCI_STEP_TIMEOUT,
        Command::new(program).args(args).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| RuntimeError::Timeout(operation))?
    .map_err(|error| RuntimeError::io(operation, error))?;
    if !output.status.success() {
        return Err(RuntimeError::Backend(format!("{operation} was rejected")));
    }
    Ok(())
}

async fn remove_temp_container(puller: &str, container_name: &str) -> Result<(), RuntimeError> {
    let _ = timeout(
        OCI_CLEANUP_TIMEOUT,
        Command::new(puller)
            .args(["rm", "--force", container_name])
            .kill_on_drop(true)
            .output(),
    )
    .await;
    Ok(())
}
