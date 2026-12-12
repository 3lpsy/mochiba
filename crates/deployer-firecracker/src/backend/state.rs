use std::collections::{BTreeSet, HashSet};
use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;

use deployer::{Bootstrap, DeployError};
use nix::fcntl::{Flock, FlockArg};
use uuid::Uuid;

use crate::config::{FirecrackerConfig, ParsedSubnet};
use crate::layout::{
    LeaseMetadata, VmLayout, lease_file_path, leases_dir, read_lease, remove_dir_under_state_dir,
    staging_dir, write_lease_create_new,
};

impl FirecrackerConfig {
    pub(crate) async fn ensure_state_dir(&self) -> Result<(), DeployError> {
        self.validate()?;
        let state_dir = self.state_dir.clone();
        tokio::task::spawn_blocking(move || {
            let meta = fs::symlink_metadata(&state_dir).map_err(|_| DeployError::Unavailable)?;
            let uid = nix::unistd::geteuid().as_raw();
            if meta.file_type().is_symlink()
                || !meta.is_dir()
                || meta.uid() != uid
                || meta.permissions().mode() & 0o022 != 0
                || fs::canonicalize(&state_dir).map_err(|_| DeployError::Unavailable)? != state_dir
            {
                return Err(DeployError::Invalid);
            }
            ensure_private_subdir(&leases_dir(&state_dir))?;
            ensure_private_subdir(&staging_dir(&state_dir))
        })
        .await
        .map_err(|_| DeployError::Unavailable)?
    }

    /// Reserve a lease file and optional collision-free static IPv4 under an exclusive flock.
    pub(crate) async fn reserve_lease(
        &self,
        id: Uuid,
        layout: &VmLayout,
        tap_name: &str,
    ) -> Result<LeaseMetadata, DeployError> {
        let state_dir = self.state_dir.clone();
        let static_ipv4 = self.network.static_ipv4.clone();
        let tap_name = tap_name.to_owned();
        let artifact_dir = layout.artifact_dir.clone();
        let api_socket = layout.api_socket_host.clone();
        let jailed = self.jailer.is_some();

        tokio::task::spawn_blocking(move || {
            let leases = leases_dir(&state_dir);
            let lock_file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(leases.join(".ip-alloc.lock"))
                .map_err(|_| DeployError::Unavailable)?;
            let _lock = Flock::lock(lock_file, FlockArg::LockExclusive)
                .map_err(|_| DeployError::Unavailable)?;

            let guest_ip = match static_ipv4 {
                Some(static_cfg) => {
                    let subnet = ParsedSubnet::parse(&static_cfg.subnet_cidr)?;
                    let used = collect_allocated_ips(&leases)?;
                    let ip = subnet
                        .host_ips(static_cfg.gateway_ip)
                        .find(|candidate| !used.contains(candidate))
                        .ok_or(DeployError::Conflict)?;
                    Some(ip)
                }
                None => None,
            };

            let meta = LeaseMetadata {
                compute_id: id,
                tap_name,
                guest_ip,
                artifact_dir,
                api_socket,
                jailed,
                pid: None,
                start_time_ticks: None,
            };
            write_lease_create_new(&lease_file_path(&state_dir, id), &meta)?;
            Ok(meta)
        })
        .await
        .map_err(|_| DeployError::Unavailable)?
    }
}

pub(super) fn collect_machine_ids(
    dir: &Path,
    strip_json: bool,
    out: &mut BTreeSet<Uuid>,
) -> Result<(), DeployError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
        Err(_) => return Err(DeployError::Unavailable),
    };
    for entry in entries {
        let entry = entry.map_err(|_| DeployError::Unavailable)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let candidate = if strip_json {
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            stem
        } else {
            name.as_str()
        };
        if let Some(id) = Bootstrap::parse_machine_name(candidate) {
            out.insert(id);
        }
    }
    Ok(())
}

pub(super) fn remove_staging_leftovers(state_dir: &Path, id: Uuid) {
    let stage = staging_dir(state_dir);
    let prefix = Bootstrap::machine_name(id);
    for suffix in ["-work", "-seed"] {
        let path = stage.join(format!("{prefix}{suffix}"));
        let _ = remove_dir_under_state_dir(state_dir, &path);
    }
}

fn ensure_private_subdir(path: &Path) -> Result<(), DeployError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() || !meta.is_dir() => Err(DeployError::Invalid),
        Ok(_) => fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .map_err(|_| DeployError::Unavailable),
        Err(error) if error.kind() == ErrorKind::NotFound => fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|_| DeployError::Unavailable),
        Err(_) => Err(DeployError::Unavailable),
    }
}

fn collect_allocated_ips(leases: &Path) -> Result<HashSet<Ipv4Addr>, DeployError> {
    let mut used = HashSet::new();
    for entry in fs::read_dir(leases).map_err(|_| DeployError::Unavailable)? {
        let entry = entry.map_err(|_| DeployError::Unavailable)?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".json") else {
            continue;
        };
        if Bootstrap::parse_machine_name(stem).is_none() {
            continue;
        }
        // Skip unreadable/corrupt lease files so one damaged file cannot DoS static IP allocation.
        if let Ok(Some(meta)) = read_lease(&entry.path())
            && let Some(ip) = meta.guest_ip
        {
            used.insert(ip);
        }
    }
    Ok(used)
}
