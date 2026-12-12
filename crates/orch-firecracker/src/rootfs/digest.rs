use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use orch_runtime::RuntimeError;
use sha2::{Digest, Sha256};

/// Open a regular file without following symlinks (`O_NOFOLLOW`) and verify `fstat` type.
pub(crate) fn open_regular_nofollow(
    path: &Path,
    field: &'static str,
) -> Result<File, RuntimeError> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)
        .map_err(|error| RuntimeError::io(field, error))?;
    let meta = file
        .metadata()
        .map_err(|error| RuntimeError::io(field, error))?;
    if !meta.file_type().is_file() {
        return Err(RuntimeError::invalid(
            field,
            "must be a regular file, not a directory or special file",
        ));
    }
    Ok(file)
}

/// Verify an already-opened regular file's SHA-256 without reopening the path.
pub(crate) fn verify_open_file_sha256(
    path: &Path,
    expected_hex: Option<&str>,
    field: &'static str,
) -> Result<(), RuntimeError> {
    let mut file = open_regular_nofollow(path, field)?;
    let Some(expected) = expected_hex else {
        return Ok(());
    };
    let expected_lower = expected.to_ascii_lowercase();
    let mut hasher = Sha256::new();
    let mut buffer = vec![0_u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|error| RuntimeError::io(field, error))?;
        if count == 0 {
            break;
        }
        hasher.update(&buffer[..count]);
    }
    let actual = hex::encode(hasher.finalize());
    if actual != expected_lower {
        return Err(RuntimeError::Backend(format!(
            "{field} sha256 digest mismatch"
        )));
    }
    Ok(())
}

/// Single-pass `O_NOFOLLOW` copy + SHA-256 verification into `<destination>.partial` (`0o600`),
/// renaming to `destination` only after size limits and optional digest match.
pub(crate) fn copy_and_verify_private_file(
    source: &Path,
    destination: &Path,
    expected_sha256: Option<&str>,
    max_bytes: Option<u64>,
    field: &'static str,
    operation: &'static str,
) -> Result<(), RuntimeError> {
    let mut src = open_regular_nofollow(source, field)?;
    let meta = src
        .metadata()
        .map_err(|error| RuntimeError::io(operation, error))?;
    if let Some(limit) = max_bytes
        && (meta.len() == 0 || meta.len() > limit)
    {
        return Err(RuntimeError::invalid(
            field,
            "drive size must be non-empty and within rootfs_size_mib",
        ));
    }

    let partial = destination.with_extension("partial");
    let expected_lower = expected_sha256.map(str::to_ascii_lowercase);
    let result = (|| -> Result<(), RuntimeError> {
        let mut dst = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)
            .map_err(|error| RuntimeError::io(operation, error))?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0_u8; 64 * 1024];
        let mut copied = 0_u64;
        loop {
            let count = src
                .read(&mut buffer)
                .map_err(|error| RuntimeError::io(operation, error))?;
            if count == 0 {
                break;
            }
            copied = copied.saturating_add(count as u64);
            if let Some(limit) = max_bytes
                && copied > limit
            {
                return Err(RuntimeError::invalid(
                    field,
                    "drive size exceeded rootfs_size_mib during copy",
                ));
            }
            if expected_lower.is_some() {
                hasher.update(&buffer[..count]);
            }
            dst.write_all(&buffer[..count])
                .map_err(|error| RuntimeError::io(operation, error))?;
        }
        if let Some(expected) = expected_lower {
            let actual = hex::encode(hasher.finalize());
            if actual != expected {
                return Err(RuntimeError::Backend(format!(
                    "{field} sha256 digest mismatch"
                )));
            }
        }
        dst.sync_all()
            .map_err(|error| RuntimeError::io(operation, error))?;
        drop(dst);
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600))
            .map_err(|error| RuntimeError::io(operation, error))?;
        fs::rename(&partial, destination).map_err(|error| RuntimeError::io(operation, error))?;
        Ok(())
    })();

    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Stage a kernel image either by verifying in place (direct mode) or private copy + verify (jailed mode).
/// Never hard-links into a jailed tree so `chown` cannot mutate host kernel ownership.
pub(crate) fn prepare_kernel_blocking(
    source: &Path,
    expected_sha256: Option<&str>,
    destination: Option<&Path>,
) -> Result<std::path::PathBuf, RuntimeError> {
    if let Some(dest) = destination {
        copy_and_verify_private_file(
            source,
            dest,
            expected_sha256,
            None,
            "firecracker.kernel_image_path",
            "stage Firecracker kernel",
        )?;
        Ok(dest.to_path_buf())
    } else {
        verify_open_file_sha256(source, expected_sha256, "firecracker.kernel_image_path")?;
        Ok(source.to_path_buf())
    }
}
