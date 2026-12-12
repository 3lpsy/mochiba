use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use orch_runtime::RuntimeError;

use super::digest::prepare_kernel_blocking;
use super::oci::OciImageUnpacker;

/// Paths to the prepared per-session kernel and rootfs drive ready for Firecracker boot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedBootAssets {
    pub kernel_path: PathBuf,
    pub rootfs_path: PathBuf,
    pub extra_boot_args: Option<String>,
}

/// Validate the pinned guest kernel and unpack a digest-pinned OCI image into a private ext4 drive.
#[allow(clippy::too_many_arguments)]
pub async fn prepare_oci_boot_assets(
    unpacker: &dyn OciImageUnpacker,
    image_ref: &str,
    kernel_source: &Path,
    kernel_sha256: Option<&str>,
    session_kernel_dest: Option<&Path>,
    session_rootfs_dest: &Path,
    rootfs_size_mib: u64,
) -> Result<PreparedBootAssets, RuntimeError> {
    orch_image_ref::ensure_digest_pinned(image_ref).map_err(|_| {
        RuntimeError::invalid("container_image", "must be pinned with an sha256 digest")
    })?;

    let src_kernel = kernel_source.to_path_buf();
    let dst_kernel = session_kernel_dest.map(Path::to_path_buf);
    let kernel_digest = kernel_sha256.map(str::to_owned);
    let kernel_path = tokio::task::spawn_blocking(move || {
        prepare_kernel_blocking(&src_kernel, kernel_digest.as_deref(), dst_kernel.as_deref())
    })
    .await
    .map_err(|error| RuntimeError::Backend(format!("kernel staging worker failed: {error}")))??;

    unpacker
        .unpack_to_ext4(image_ref, session_rootfs_dest, rootfs_size_mib)
        .await?;

    Ok(PreparedBootAssets {
        kernel_path,
        rootfs_path: session_rootfs_dest.to_path_buf(),
        extra_boot_args: Some("init=/gatehouse-init".to_owned()),
    })
}

pub(crate) fn write_oci_init_script(staging_root: &Path) -> Result<(), RuntimeError> {
    let init_path = staging_root.join("gatehouse-init");
    match fs::symlink_metadata(&init_path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(RuntimeError::invalid(
                "oci.init",
                "OCI image must not provide a symlink at /gatehouse-init",
            ));
        }
        Ok(_) => return Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(RuntimeError::io("inspect OCI /gatehouse-init", error));
        }
    }
    let script = "#!/bin/sh\nset -eu\nmount -t proc proc /proc 2>/dev/null || true\nmount -t sysfs sysfs /sys 2>/dev/null || true\nmount -t devtmpfs devtmpfs /dev 2>/dev/null || true\nexec /usr/local/bin/gatehouse-guest-supervisor\n";
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o755)
        .open(&init_path)
        .map_err(|error| RuntimeError::io("create OCI /gatehouse-init bootstrap", error))?;
    file.write_all(script.as_bytes())
        .map_err(|error| RuntimeError::io("write OCI /gatehouse-init bootstrap", error))?;
    file.sync_all()
        .map_err(|error| RuntimeError::io("sync OCI /gatehouse-init bootstrap", error))?;
    Ok(())
}
