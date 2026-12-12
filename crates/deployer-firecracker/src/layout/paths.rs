use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use deployer::{Bootstrap, DeployError};
use uuid::Uuid;

use crate::config::{FirecrackerConfig, FirecrackerJailerConfig};

pub(crate) const MAX_KERNEL_BYTES: u64 = 512 * 1024 * 1024;
pub(crate) const MAX_BYO_ROOTFS_BYTES: u64 = 65_536 * 1024 * 1024;

/// Resolved program and arguments for spawning direct Firecracker or jailer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VmmCommand {
    pub(crate) program: PathBuf,
    pub(crate) args: Vec<String>,
}

/// Host and VMM-visible paths for one Firecracker microVM lease.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct VmLayout {
    pub(crate) vm_id: String,
    pub(crate) artifact_dir: PathBuf,
    pub(crate) chroot_root: Option<PathBuf>,
    pub(crate) api_socket_host: PathBuf,
    pub(crate) api_socket_vmm: PathBuf,
    pub(crate) rootfs_host: PathBuf,
    pub(crate) rootfs_vmm: PathBuf,
    pub(crate) seed_host: PathBuf,
    pub(crate) seed_vmm: PathBuf,
    pub(crate) kernel_staged_host: Option<PathBuf>,
    pub(crate) kernel_vmm_override: Option<PathBuf>,
}

impl VmLayout {
    pub(crate) fn resolve(config: &FirecrackerConfig, id: Uuid) -> Self {
        let vm_id = Bootstrap::machine_name(id);
        if config.jailer.is_some() {
            let exec_name = exec_file_name(&config.firecracker_bin);
            let artifact_dir = config.state_dir.join("j").join(exec_name).join(&vm_id);
            let root = artifact_dir.join("root");
            let resources = root.join("resources");
            let run_dir = root.join("run");
            Self {
                vm_id,
                artifact_dir,
                chroot_root: Some(root),
                api_socket_host: run_dir.join("api.sock"),
                api_socket_vmm: PathBuf::from("/run/api.sock"),
                rootfs_host: resources.join("rootfs.ext4"),
                rootfs_vmm: PathBuf::from("/resources/rootfs.ext4"),
                seed_host: resources.join("seed.ext4"),
                seed_vmm: PathBuf::from("/resources/seed.ext4"),
                kernel_staged_host: Some(resources.join("kernel")),
                kernel_vmm_override: Some(PathBuf::from("/resources/kernel")),
            }
        } else {
            let artifact_dir = config.state_dir.join(&vm_id);
            let api_socket = artifact_dir.join("api.sock");
            let rootfs = artifact_dir.join("rootfs.ext4");
            let seed = artifact_dir.join("seed.ext4");
            Self {
                vm_id,
                artifact_dir,
                chroot_root: None,
                api_socket_host: api_socket.clone(),
                api_socket_vmm: api_socket,
                rootfs_host: rootfs.clone(),
                rootfs_vmm: rootfs,
                seed_host: seed.clone(),
                seed_vmm: seed,
                kernel_staged_host: None,
                kernel_vmm_override: None,
            }
        }
    }

    /// Create the per-VM `0o700` artifact tree and optional jailer `root/{run,resources}` subdirs.
    pub(crate) fn create_dirs(&self) -> Result<(), DeployError> {
        if let Some(parent) = self.artifact_dir.parent() {
            fs::create_dir_all(parent).map_err(|_| DeployError::Unavailable)?;
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&self.artifact_dir)
            .map_err(|error| {
                if error.kind() == ErrorKind::AlreadyExists {
                    DeployError::Conflict
                } else {
                    DeployError::Unavailable
                }
            })?;
        if let Some(root) = &self.chroot_root {
            fs::DirBuilder::new()
                .mode(0o755)
                .create(root)
                .map_err(|_| DeployError::Unavailable)?;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(root.join("run"))
                .map_err(|_| DeployError::Unavailable)?;
            fs::DirBuilder::new()
                .mode(0o700)
                .create(root.join("resources"))
                .map_err(|_| DeployError::Unavailable)?;
        }
        Ok(())
    }

    /// Transfer ownership of chroot dirs and staged assets (`kernel`, `rootfs.ext4`, optional `seed.ext4`).
    pub(crate) fn apply_jail_ownership(
        &self,
        jailer: &FirecrackerJailerConfig,
        has_seed: bool,
    ) -> Result<(), DeployError> {
        let Some(root) = &self.chroot_root else {
            return Ok(());
        };
        let uid = nix::unistd::Uid::from_raw(jailer.uid);
        let gid = nix::unistd::Gid::from_raw(jailer.gid);
        let needs_chown = nix::unistd::geteuid() != uid || nix::unistd::getegid() != gid;
        if needs_chown && !nix::unistd::geteuid().is_root() {
            return Err(DeployError::Unavailable);
        }

        let mut targets = vec![
            root.join("run"),
            root.join("resources"),
            self.rootfs_host.clone(),
        ];
        if let Some(kernel) = &self.kernel_staged_host {
            targets.push(kernel.clone());
        }
        if has_seed {
            targets.push(self.seed_host.clone());
        }
        if needs_chown {
            for target in &targets {
                nix::unistd::chown(target, Some(uid), Some(gid))
                    .map_err(|_| DeployError::Unavailable)?;
            }
        }
        Ok(())
    }

    pub(crate) fn vmm_kernel_path(&self, host_kernel: &Path) -> Result<String, DeployError> {
        let path = self.kernel_vmm_override.as_deref().unwrap_or(host_kernel);
        path_to_str(path)
    }

    pub(crate) fn build_vmm_command(
        &self,
        config: &FirecrackerConfig,
    ) -> Result<VmmCommand, DeployError> {
        let api_sock = path_to_str(&self.api_socket_vmm)?;
        if let Some(jailer) = &config.jailer {
            let exec_file = path_to_str(&config.firecracker_bin)?;
            let chroot_base = path_to_str(&config.state_dir.join("j"))?;
            Ok(VmmCommand {
                program: jailer.bin.clone(),
                args: vec![
                    "--id".to_owned(),
                    self.vm_id.clone(),
                    "--exec-file".to_owned(),
                    exec_file,
                    "--uid".to_owned(),
                    jailer.uid.to_string(),
                    "--gid".to_owned(),
                    jailer.gid.to_string(),
                    "--chroot-base-dir".to_owned(),
                    chroot_base,
                    "--".to_owned(),
                    "--api-sock".to_owned(),
                    api_sock,
                ],
            })
        } else {
            Ok(VmmCommand {
                program: config.firecracker_bin.clone(),
                args: vec![
                    "--id".to_owned(),
                    self.vm_id.clone(),
                    "--api-sock".to_owned(),
                    api_sock,
                ],
            })
        }
    }
}

pub(crate) fn exec_file_name(firecracker_bin: &Path) -> &str {
    firecracker_bin
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("firecracker")
}

pub(crate) fn leases_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("leases")
}

pub(crate) fn staging_dir(state_dir: &Path) -> PathBuf {
    state_dir.join("staging")
}

pub(crate) fn path_to_str(path: &Path) -> Result<String, DeployError> {
    path.to_str().map(str::to_owned).ok_or(DeployError::Invalid)
}
