use std::fs;
use std::net::Ipv4Addr;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use deployer::{Bootstrap, DeployError};
use tokio::process::Command;

use super::bootstrap::inject_bootstrap_files;
use super::files::{ORAS_TIMEOUT, partial_path, run_bounded};
use crate::extract::{apply_deferred_dir_modes, extract_layers_deferred};
use crate::layout::resolve_layers;
use crate::safety::{DEFAULT_MAX_ENTRIES, ExtractionBudget, remove_dir_all_nofollow};

const MKFS_TIMEOUT: Duration = Duration::from_secs(300);
const MIN_EXT4_MIB: u32 = 16;
const MAX_EXT4_MIB: u32 = 65_536;

static STAGING_NONCE: AtomicU64 = AtomicU64::new(1);

struct StagingGuard {
    staging_dir: PathBuf,
    partial: PathBuf,
    keep_partial: bool,
}

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = remove_dir_all_nofollow(&self.staging_dir);
        if !self.keep_partial {
            let _ = fs::remove_file(&self.partial);
        }
    }
}

/// External tool paths used to fetch OCI images and construct ext4 rootfs drives.
#[derive(Debug, Clone)]
pub struct OciTools {
    pub oras_bin: PathBuf,
    pub mkfs_ext4_bin: PathBuf,
}

impl Default for OciTools {
    fn default() -> Self {
        Self {
            oras_bin: PathBuf::from("oras"),
            mkfs_ext4_bin: PathBuf::from("mkfs.ext4"),
        }
    }
}

/// Guest bootstrap payloads injected into an OCI-derived ext4 rootfs before formatting.
pub struct OciBootstrapSpec<'a> {
    pub machine_name: &'a str,
    pub init_script: &'a str,
    pub bootstrap: &'a Bootstrap,
    pub dns_servers: &'a [Ipv4Addr],
}

/// Pull a digest-pinned OCI image, unpack safely, inject bootstrap + init, and build an ext4 drive.
pub async fn prepare_oci_ext4(
    image_ref: &str,
    work_dir: &Path,
    dest_ext4: &Path,
    size_mib: u32,
    spec: &OciBootstrapSpec<'_>,
    tools: &OciTools,
) -> Result<(), DeployError> {
    orch_image_ref::ensure_digest_pinned(image_ref).map_err(|_| DeployError::Invalid)?;
    if !(MIN_EXT4_MIB..=MAX_EXT4_MIB).contains(&size_mib) {
        return Err(DeployError::Invalid);
    }

    let nonce = STAGING_NONCE.fetch_add(1, Ordering::Relaxed);
    let staging_dir = work_dir.join(format!("oci-staging-{}-{nonce}", std::process::id()));
    let oci_bundle = staging_dir.join("oci-bundle");
    let rootfs_dir = staging_dir.join("rootfs");
    let partial = partial_path(dest_ext4);

    let mut guard = StagingGuard {
        staging_dir: staging_dir.clone(),
        partial: partial.clone(),
        keep_partial: false,
    };

    create_private_dir(&staging_dir)?;
    create_private_dir(&rootfs_dir)?;

    run_bounded(
        Command::new(&tools.oras_bin)
            .args(["copy", image_ref, "--to-oci-layout"])
            .arg(&oci_bundle),
        ORAS_TIMEOUT,
    )
    .await?;

    let image_ref_owned = image_ref.to_owned();
    let oci_bundle_owned = oci_bundle.clone();
    let rootfs_owned = rootfs_dir.clone();
    let endpoint = spec.bootstrap.endpoint.clone();
    let server_ca = spec.bootstrap.server_ca.clone();
    let token = spec.bootstrap.token.clone();
    let worker_toml = spec.bootstrap.orchestrator_config.clone();
    let machine_name = spec.machine_name.to_owned();
    let init_script = spec.init_script.to_owned();
    let dns_servers = spec.dns_servers.to_vec();
    let max_bytes = u64::from(size_mib) * 1024 * 1024;

    tokio::task::spawn_blocking(move || {
        let layers = resolve_layers(&oci_bundle_owned, &image_ref_owned)?;
        let mut budget = ExtractionBudget::new(max_bytes, DEFAULT_MAX_ENTRIES);
        let mut deferred = extract_layers_deferred(&layers, &rootfs_owned, &mut budget)?;
        inject_bootstrap_files(
            &rootfs_owned,
            &token,
            &server_ca,
            &worker_toml,
            &endpoint,
            &machine_name,
            &dns_servers,
            &init_script,
        )?;
        // Apply restrictive directory modes after bootstrap writes so read-only /var cannot fail.
        deferred.remove_path(&rootfs_owned.join("var/lib/mochiba/bootstrap"));
        apply_deferred_dir_modes(deferred)
    })
    .await
    .map_err(|_| DeployError::Unavailable)??;

    let size_arg = format!("{}K", u64::from(size_mib) * 1024);
    run_bounded(
        Command::new(&tools.mkfs_ext4_bin)
            .args([
                "-q",
                "-F",
                "-L",
                "rootfs",
                "-m",
                "0",
                "-E",
                "root_owner=0:0,lazy_itable_init=1,lazy_journal_init=1",
                "-d",
            ])
            .arg(&rootfs_dir)
            .arg(&partial)
            .arg(&size_arg),
        MKFS_TIMEOUT,
    )
    .await?;

    fs::set_permissions(&partial, fs::Permissions::from_mode(0o600))
        .map_err(|_| DeployError::Unavailable)?;
    fs::rename(&partial, dest_ext4).map_err(|_| DeployError::Unavailable)?;
    guard.keep_partial = true;
    Ok(())
}

fn create_private_dir(path: &Path) -> Result<(), DeployError> {
    fs::DirBuilder::new()
        .mode(0o700)
        .create(path)
        .map_err(|_| DeployError::Unavailable)
}
