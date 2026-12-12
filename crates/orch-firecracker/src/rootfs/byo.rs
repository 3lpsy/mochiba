use std::path::Path;

use orch_runtime::RuntimeError;

use super::digest::{copy_and_verify_private_file, prepare_kernel_blocking};
use super::init::PreparedBootAssets;

/// Validate the operator kernel + base drive in a single `O_NOFOLLOW` pass and clone a private writable rootfs.
pub async fn prepare_byo_boot_assets(
    kernel_source: &Path,
    kernel_sha256: Option<&str>,
    rootfs_source: &Path,
    rootfs_sha256: Option<&str>,
    session_kernel_dest: Option<&Path>,
    session_rootfs_dest: &Path,
    max_drive_size_mib: u64,
) -> Result<PreparedBootAssets, RuntimeError> {
    let max_bytes = max_drive_size_mib
        .checked_mul(1024 * 1024)
        .ok_or_else(|| RuntimeError::invalid("firecracker.rootfs_size_mib", "overflows u64"))?;

    let src_rootfs = rootfs_source.to_path_buf();
    let dst_rootfs = session_rootfs_dest.to_path_buf();
    let src_kernel = kernel_source.to_path_buf();
    let dst_kernel = session_kernel_dest.map(Path::to_path_buf);
    let kernel_digest = kernel_sha256.map(str::to_owned);
    let rootfs_digest = rootfs_sha256.map(str::to_owned);

    tokio::task::spawn_blocking(move || -> Result<PreparedBootAssets, RuntimeError> {
        let kernel_path =
            prepare_kernel_blocking(&src_kernel, kernel_digest.as_deref(), dst_kernel.as_deref())?;
        copy_and_verify_private_file(
            &src_rootfs,
            &dst_rootfs,
            rootfs_digest.as_deref(),
            Some(max_bytes),
            "firecracker.rootfs_image_path",
            "clone BYO rootfs drive",
        )?;
        Ok(PreparedBootAssets {
            kernel_path,
            rootfs_path: dst_rootfs,
            extra_boot_args: None,
        })
    })
    .await
    .map_err(|error| RuntimeError::Backend(format!("BYO drive clone worker failed: {error}")))?
}
