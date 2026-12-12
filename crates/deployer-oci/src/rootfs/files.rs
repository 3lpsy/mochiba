use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use deployer::DeployError;
use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::safety::{is_valid_sha256_hex, open_regular_nofollow};

pub(super) const ORAS_TIMEOUT: Duration = Duration::from_secs(600);
const COPY_BUF_BYTES: usize = 64 * 1024;

/// Fetch a digest-pinned OCI blob via `oras`, verify bounded size and SHA-256, and atomically rename.
pub async fn fetch_verified_blob(
    blob_ref: &str,
    dest_raw: &Path,
    max_bytes: u64,
    oras_bin: &Path,
) -> Result<(), DeployError> {
    let expected_hex = orch_image_ref::sha256_hex(blob_ref)
        .map_err(|_| DeployError::Invalid)?
        .to_owned();
    let partial = partial_path(dest_raw);
    let _ = fs::remove_file(&partial);

    let result = async {
        run_bounded(
            Command::new(oras_bin)
                .args(["blob", "fetch", "--output"])
                .arg(&partial)
                .arg(blob_ref),
            ORAS_TIMEOUT,
        )
        .await?;

        let partial_owned = partial.clone();
        tokio::task::spawn_blocking(move || {
            verify_regular_file(&partial_owned, Some(&expected_hex), max_bytes)?;
            fs::set_permissions(&partial_owned, fs::Permissions::from_mode(0o600))
                .map_err(|_| DeployError::Unavailable)
        })
        .await
        .map_err(|_| DeployError::Unavailable)??;

        fs::rename(&partial, dest_raw).map_err(|_| DeployError::Unavailable)
    }
    .await;

    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Single-pass `O_NOFOLLOW` copy + bounded size + optional SHA-256 verification into `dest`.
pub fn copy_and_verify_regular(
    src: &Path,
    dest: &Path,
    expected_sha256: Option<&str>,
    max_bytes: u64,
) -> Result<(), DeployError> {
    let expected_lower = validate_optional_sha256(expected_sha256)?;
    let mut input = open_regular_nofollow(src)?;
    let meta = input.metadata().map_err(|_| DeployError::Unavailable)?;
    if meta.len() == 0 || meta.len() > max_bytes {
        return Err(DeployError::Invalid);
    }

    let partial = partial_path(dest);
    let result = (|| -> Result<(), DeployError> {
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .mode(0o600)
            .open(&partial)
            .map_err(|_| DeployError::Unavailable)?;
        let mut hasher = Sha256::new();
        let mut buf = vec![0_u8; COPY_BUF_BYTES];
        let mut copied = 0_u64;
        loop {
            let count = input.read(&mut buf).map_err(|_| DeployError::Unavailable)?;
            if count == 0 {
                break;
            }
            copied = copied
                .checked_add(count as u64)
                .ok_or(DeployError::Invalid)?;
            if copied > max_bytes {
                return Err(DeployError::Invalid);
            }
            if expected_lower.is_some() {
                hasher.update(&buf[..count]);
            }
            output
                .write_all(&buf[..count])
                .map_err(|_| DeployError::Unavailable)?;
        }
        if copied == 0 {
            return Err(DeployError::Invalid);
        }
        if let Some(expected) = expected_lower
            && hex::encode(hasher.finalize()) != expected
        {
            return Err(DeployError::Invalid);
        }
        output.sync_all().map_err(|_| DeployError::Unavailable)?;
        drop(output);
        fs::set_permissions(&partial, fs::Permissions::from_mode(0o600))
            .map_err(|_| DeployError::Unavailable)?;
        fs::rename(&partial, dest).map_err(|_| DeployError::Unavailable)
    })();

    if result.is_err() {
        let _ = fs::remove_file(&partial);
    }
    result
}

/// Verify an existing file via `O_NOFOLLOW` + regular-file `fstat` + bounded size and optional SHA-256.
pub fn verify_regular_file(
    path: &Path,
    expected_sha256: Option<&str>,
    max_bytes: u64,
) -> Result<(), DeployError> {
    let expected_lower = validate_optional_sha256(expected_sha256)?;
    let mut input = open_regular_nofollow(path)?;
    let meta = input.metadata().map_err(|_| DeployError::Unavailable)?;
    if meta.len() == 0 || meta.len() > max_bytes {
        return Err(DeployError::Invalid);
    }
    let Some(expected) = expected_lower else {
        return Ok(());
    };
    let mut hasher = Sha256::new();
    let mut buf = vec![0_u8; COPY_BUF_BYTES];
    let mut total = 0_u64;
    loop {
        let count = input.read(&mut buf).map_err(|_| DeployError::Unavailable)?;
        if count == 0 {
            break;
        }
        total = total
            .checked_add(count as u64)
            .ok_or(DeployError::Invalid)?;
        if total > max_bytes {
            return Err(DeployError::Invalid);
        }
        hasher.update(&buf[..count]);
    }
    if hex::encode(hasher.finalize()) != expected {
        return Err(DeployError::Invalid);
    }
    Ok(())
}

pub(super) fn partial_path(dest: &Path) -> PathBuf {
    let mut os = OsString::from(dest.as_os_str());
    os.push(".partial");
    PathBuf::from(os)
}

fn validate_optional_sha256(expected: Option<&str>) -> Result<Option<String>, DeployError> {
    let Some(hex) = expected else {
        return Ok(None);
    };
    if !is_valid_sha256_hex(hex) {
        return Err(DeployError::Invalid);
    }
    Ok(Some(hex.to_ascii_lowercase()))
}

pub(super) async fn run_bounded(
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
