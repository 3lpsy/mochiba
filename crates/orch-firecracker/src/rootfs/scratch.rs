use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use orch_runtime::RuntimeError;
use tokio::fs::{self, OpenOptions};
use tokio::process::Command;
use tokio::time::timeout;

const MKFS_TIMEOUT: Duration = Duration::from_secs(120);

/// Create a sparse private raw image file (`0o600`) atomically via `<destination>.partial`.
pub async fn create_sparse_drive(destination: &Path, size_mib: u64) -> Result<(), RuntimeError> {
    let bytes = size_mib
        .checked_mul(1024 * 1024)
        .ok_or_else(|| RuntimeError::invalid("drive.size_mib", "exceeds addressable file size"))?;
    let partial = destination.with_extension("partial");
    let result = async {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)
            .await
            .map_err(|error| RuntimeError::io("create sparse drive file", error))?;
        file.set_len(bytes)
            .await
            .map_err(|error| RuntimeError::io("resize sparse drive file", error))?;
        file.sync_all()
            .await
            .map_err(|error| RuntimeError::io("sync sparse drive file", error))?;
        drop(file);
        fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))
            .await
            .map_err(|error| RuntimeError::io("protect sparse drive file", error))?;
        fs::rename(&partial, destination)
            .await
            .map_err(|error| RuntimeError::io("publish sparse drive file", error))?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(&partial).await;
    }
    result
}

/// Build an ext4 filesystem image (`0o600`), optionally populated from `populate_dir` (`-d`).
pub async fn format_ext4_drive(
    mkfs_ext4_bin: &str,
    destination: &Path,
    size_mib: u64,
    label: &str,
    populate_dir: Option<&Path>,
) -> Result<(), RuntimeError> {
    format_ext4_drive_with_owner(
        mkfs_ext4_bin,
        destination,
        size_mib,
        label,
        populate_dir,
        (0, 0),
    )
    .await
}

/// Build an ext4 filesystem image (`0o600`) with explicit `root_owner=<uid>:<gid>`.
pub async fn format_ext4_drive_with_owner(
    mkfs_ext4_bin: &str,
    destination: &Path,
    size_mib: u64,
    label: &str,
    populate_dir: Option<&Path>,
    root_owner: (u32, u32),
) -> Result<(), RuntimeError> {
    if label.is_empty()
        || label.len() > 16
        || !label
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
    {
        return Err(RuntimeError::invalid(
            "drive.label",
            "must be 1-16 ASCII identifier characters",
        ));
    }
    let bytes = size_mib
        .checked_mul(1024 * 1024)
        .ok_or_else(|| RuntimeError::invalid("drive.size_mib", "exceeds addressable file size"))?;
    let partial = destination.with_extension("partial");

    let result = async {
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&partial)
            .await
            .map_err(|error| RuntimeError::io("create ext4 drive image", error))?;
        file.set_len(bytes)
            .await
            .map_err(|error| RuntimeError::io("resize ext4 drive image", error))?;
        drop(file);

        let partial_str = partial
            .to_str()
            .ok_or_else(|| RuntimeError::invalid("drive.path", "must be valid UTF-8"))?;
        let (uid, gid) = root_owner;
        if let Some(dir) = populate_dir
            && root_owner != (0, 0)
            && nix::unistd::geteuid().is_root()
        {
            chown_tree_no_follow(
                dir,
                nix::unistd::Uid::from_raw(uid),
                nix::unistd::Gid::from_raw(gid),
            );
        }
        let mut args: Vec<String> = vec![
            "-q".to_owned(),
            "-F".to_owned(),
            "-L".to_owned(),
            label.to_owned(),
            "-m".to_owned(),
            "0".to_owned(),
            "-E".to_owned(),
            format!("root_owner={uid}:{gid},lazy_itable_init=1,lazy_journal_init=1"),
        ];
        if let Some(dir) = populate_dir {
            let dir_str = dir.to_str().ok_or_else(|| {
                RuntimeError::invalid("drive.populate_dir", "must be valid UTF-8")
            })?;
            args.push("-d".to_owned());
            args.push(dir_str.to_owned());
        }
        args.push(partial_str.to_owned());

        let output = timeout(
            MKFS_TIMEOUT,
            Command::new(mkfs_ext4_bin)
                .args(&args)
                .kill_on_drop(true)
                .output(),
        )
        .await
        .map_err(|_| RuntimeError::Timeout("run mkfs.ext4"))?
        .map_err(|error| RuntimeError::io("run mkfs.ext4", error))?;
        if !output.status.success() {
            return Err(RuntimeError::Backend(
                "mkfs.ext4 failed to format microVM drive image".to_owned(),
            ));
        }

        fs::set_permissions(&partial, std::fs::Permissions::from_mode(0o600))
            .await
            .map_err(|error| RuntimeError::io("protect ext4 drive image", error))?;
        fs::rename(&partial, destination)
            .await
            .map_err(|error| RuntimeError::io("publish ext4 drive image", error))?;
        Ok(())
    }
    .await;

    if result.is_err() {
        let _ = fs::remove_file(&partial).await;
    }
    result
}

/// Recursively align ownership inside `root` before `mkfs.ext4 -d` without following symlinks.
pub(crate) fn chown_tree_no_follow(root: &Path, uid: nix::unistd::Uid, gid: nix::unistd::Gid) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            continue;
        };
        let _ = nix::unistd::fchownat(
            nix::fcntl::AT_FDCWD,
            &current,
            Some(uid),
            Some(gid),
            nix::fcntl::AtFlags::AT_SYMLINK_NOFOLLOW,
        );
        if meta.is_dir()
            && let Ok(entries) = std::fs::read_dir(&current)
        {
            for entry in entries.flatten() {
                stack.push(entry.path());
            }
        }
    }
}
