use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::net::Ipv4Addr;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use deployer::{Bootstrap, DeployError};
use tokio::process::Command;
use uuid::Uuid;

const SEED_EXT4_SIZE_KIB: &str = "4096K";
const MKFS_TIMEOUT: Duration = Duration::from_secs(60);

struct StagingCleanupGuard {
    dir: PathBuf,
}

impl Drop for StagingCleanupGuard {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.dir, fs::Permissions::from_mode(0o700));
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Build an ext4 seed drive (`mochiba-seed`) for BYO rootfs mode from an out-of-chroot `0o700` staging dir.
pub(crate) async fn build_seed_ext4(
    staging_root: &Path,
    dest_seed: &Path,
    id: Uuid,
    bootstrap: &Bootstrap,
    dns_servers: &[Ipv4Addr],
    mkfs_ext4_bin: &Path,
) -> Result<(), DeployError> {
    bootstrap.ensure_zero_secret()?;
    let machine_name = Bootstrap::machine_name(id);
    let seed_stage = staging_root.join(format!("{machine_name}-seed"));
    let _ = fs::remove_dir_all(&seed_stage);
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&seed_stage)
        .map_err(|_| DeployError::Unavailable)?;
    let _guard = StagingCleanupGuard {
        dir: seed_stage.clone(),
    };

    let files = [
        ("token", bootstrap.token.as_str()),
        ("ca.pem", bootstrap.server_ca.as_str()),
        ("worker.toml", bootstrap.orchestrator_config.as_str()),
        ("endpoint", bootstrap.endpoint.as_str()),
        ("machine-name", machine_name.as_str()),
    ];
    for (name, content) in files {
        write_seed_file(&seed_stage.join(name), content.as_bytes())?;
    }
    if !dns_servers.is_empty() {
        let mut resolv = String::new();
        for ip in dns_servers {
            let _ = writeln!(resolv, "nameserver {ip}");
        }
        write_seed_file(&seed_stage.join("resolv.conf"), resolv.as_bytes())?;
    }

    let partial = partial_path(dest_seed);
    let _ = fs::remove_file(&partial);
    let mkfs_result = tokio::time::timeout(
        MKFS_TIMEOUT,
        Command::new(mkfs_ext4_bin)
            .args([
                "-q",
                "-F",
                "-L",
                "mochiba-seed",
                "-m",
                "0",
                "-E",
                "root_owner=0:0,lazy_itable_init=1,lazy_journal_init=1",
                "-d",
            ])
            .arg(&seed_stage)
            .arg(&partial)
            .arg(SEED_EXT4_SIZE_KIB)
            .kill_on_drop(true)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    )
    .await;

    let status = match mkfs_result {
        Ok(Ok(status)) if status.success() => status,
        _ => {
            let _ = fs::remove_file(&partial);
            return Err(DeployError::Unavailable);
        }
    };
    let _ = status;

    if fs::set_permissions(&partial, fs::Permissions::from_mode(0o600)).is_err()
        || fs::rename(&partial, dest_seed).is_err()
    {
        let _ = fs::remove_file(&partial);
        return Err(DeployError::Unavailable);
    }
    Ok(())
}

fn write_seed_file(path: &Path, content: &[u8]) -> Result<(), DeployError> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .mode(0o400)
        .open(path)
        .map_err(|_| DeployError::Unavailable)?;
    file.write_all(content)
        .map_err(|_| DeployError::Unavailable)?;
    file.sync_all().map_err(|_| DeployError::Unavailable)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o400))
        .map_err(|_| DeployError::Unavailable)
}

fn partial_path(dest: &Path) -> PathBuf {
    let mut os = OsString::from(dest.as_os_str());
    os.push(".partial");
    PathBuf::from(os)
}
