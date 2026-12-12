use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use deployer::DeployError;

use crate::safety::{ensure_no_symlink_ancestors, remove_path_nofollow};

#[allow(clippy::too_many_arguments)]
pub(super) fn inject_bootstrap_files(
    rootfs: &Path,
    token: &str,
    server_ca: &str,
    worker_toml: &str,
    endpoint: &str,
    machine_name: &str,
    dns_servers: &[Ipv4Addr],
    init_script: &str,
) -> Result<(), DeployError> {
    let bootstrap_rel = Path::new("var/lib/mochiba/bootstrap");
    ensure_no_symlink_ancestors(rootfs, bootstrap_rel)?;
    ensure_dirs_nofollow(rootfs, bootstrap_rel)?;
    let bootstrap_dir = rootfs.join(bootstrap_rel);
    fs::set_permissions(&bootstrap_dir, fs::Permissions::from_mode(0o700))
        .map_err(|_| DeployError::Unavailable)?;

    let files = [
        ("token", token),
        ("ca.pem", server_ca),
        ("worker.toml", worker_toml),
        ("endpoint", endpoint),
        ("machine-name", machine_name),
    ];
    for (name, content) in files {
        let target = bootstrap_dir.join(name);
        remove_path_nofollow(&target)?;
        write_file_nofollow(&target, content.as_bytes(), 0o600)?;
    }
    if !dns_servers.is_empty() {
        let mut resolv = String::new();
        for ip in dns_servers {
            let _ = writeln!(resolv, "nameserver {ip}");
        }
        let target = bootstrap_dir.join("resolv.conf");
        remove_path_nofollow(&target)?;
        write_file_nofollow(&target, resolv.as_bytes(), 0o600)?;
    }

    let init_path = rootfs.join("gatehouse-worker-init");
    write_file_nofollow(&init_path, init_script.as_bytes(), 0o755)
}

fn ensure_dirs_nofollow(root: &Path, rel: &Path) -> Result<(), DeployError> {
    let mut cursor = root.to_path_buf();
    for component in rel.components() {
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => {
                return Err(DeployError::Invalid);
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                fs::DirBuilder::new()
                    .mode(0o755)
                    .create(&cursor)
                    .map_err(|_| DeployError::Unavailable)?;
            }
            Err(_) => return Err(DeployError::Unavailable),
        }
    }
    Ok(())
}

fn write_file_nofollow(path: &Path, content: &[u8], mode: u32) -> Result<(), DeployError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(libc::O_NOFOLLOW)
        .mode(mode)
        .open(path)
        .map_err(|error| {
            if matches!(
                error.kind(),
                std::io::ErrorKind::AlreadyExists | std::io::ErrorKind::InvalidInput
            ) || error.raw_os_error() == Some(libc::ELOOP)
            {
                DeployError::Invalid
            } else {
                DeployError::Unavailable
            }
        })?;
    file.write_all(content)
        .map_err(|_| DeployError::Unavailable)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|_| DeployError::Unavailable)
}
