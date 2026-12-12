use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use orch_runtime::RuntimeError;

use super::cleanup::{ensure_vm_id, path_str};
use crate::config::{FirecrackerBackendConfig, JailerConfig};

/// Resolved executable and arguments for launching a Firecracker VMM (direct or jailed).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VmmCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
}

/// Host and guest-visible (chroot) paths for one Firecracker microVM session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionLayout {
    pub vm_id: String,
    pub artifact_dir: PathBuf,
    pub chroot_root: Option<PathBuf>,
    pub api_socket_host: PathBuf,
    pub api_socket_vmm: PathBuf,
    pub vsock_uds_host: PathBuf,
    pub vsock_uds_vmm: PathBuf,
    pub rootfs_host: PathBuf,
    pub rootfs_vmm: PathBuf,
    pub scratch_host: PathBuf,
    pub scratch_vmm: PathBuf,
    pub workspace_host: PathBuf,
    pub workspace_vmm: PathBuf,
    pub kernel_staged_host: Option<PathBuf>,
    pub kernel_vmm_override: Option<PathBuf>,
}

impl SessionLayout {
    /// Resolve the expected per-VM artifact directory for `vm_id` in direct or jailed mode.
    pub fn artifact_dir_for(
        config: &FirecrackerBackendConfig,
        vm_id: &str,
    ) -> Result<PathBuf, RuntimeError> {
        ensure_vm_id(vm_id)?;
        if config.jailer.is_some() {
            let exec_name = config
                .firecracker_bin
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("firecracker");
            Ok(config.state_dir.join("j").join(exec_name).join(vm_id))
        } else {
            Ok(config.state_dir.join(vm_id))
        }
    }

    /// Resolve the expected host API socket path for `vm_id` in direct or jailed mode.
    pub fn api_socket_path_for(
        config: &FirecrackerBackendConfig,
        vm_id: &str,
    ) -> Result<PathBuf, RuntimeError> {
        let artifact_dir = Self::artifact_dir_for(config, vm_id)?;
        if config.jailer.is_some() {
            Ok(artifact_dir.join("root").join("run").join("api.sock"))
        } else {
            Ok(artifact_dir.join("api.sock"))
        }
    }

    /// Allocate an isolated `0o700` session directory under `config.state_dir`.
    pub fn create(config: &FirecrackerBackendConfig, vm_id: &str) -> Result<Self, RuntimeError> {
        let artifact_dir = Self::artifact_dir_for(config, vm_id)?;
        fs::create_dir_all(&artifact_dir)
            .map_err(|error| RuntimeError::io("create Firecracker session directory", error))?;
        fs::set_permissions(&artifact_dir, fs::Permissions::from_mode(0o700))
            .map_err(|error| RuntimeError::io("protect Firecracker session directory", error))?;

        if config.jailer.is_some() {
            // Firecracker's jailer chroots to <state_dir>/j/<exec-file-name>/<id>/root.
            let root = artifact_dir.join("root");
            let resources = root.join("resources");
            let run_dir = root.join("run");
            fs::create_dir_all(&resources)
                .map_err(|error| RuntimeError::io("create jailer resources directory", error))?;
            fs::create_dir_all(&run_dir)
                .map_err(|error| RuntimeError::io("create jailer run directory", error))?;
            Ok(Self {
                vm_id: vm_id.to_owned(),
                artifact_dir,
                chroot_root: Some(root),
                api_socket_host: run_dir.join("api.sock"),
                api_socket_vmm: PathBuf::from("/run/api.sock"),
                vsock_uds_host: run_dir.join("vsock.sock"),
                vsock_uds_vmm: PathBuf::from("/run/vsock.sock"),
                rootfs_host: resources.join("rootfs.ext4"),
                rootfs_vmm: PathBuf::from("/resources/rootfs.ext4"),
                scratch_host: resources.join("scratch.ext4"),
                scratch_vmm: PathBuf::from("/resources/scratch.ext4"),
                workspace_host: resources.join("workspace.ext4"),
                workspace_vmm: PathBuf::from("/resources/workspace.ext4"),
                kernel_staged_host: Some(resources.join("kernel")),
                kernel_vmm_override: Some(PathBuf::from("/resources/kernel")),
            })
        } else {
            let api_socket = artifact_dir.join("api.sock");
            let vsock_uds = artifact_dir.join("vsock.sock");
            let rootfs = artifact_dir.join("rootfs.ext4");
            let scratch = artifact_dir.join("scratch.ext4");
            let workspace = artifact_dir.join("workspace.ext4");
            Ok(Self {
                vm_id: vm_id.to_owned(),
                artifact_dir,
                chroot_root: None,
                api_socket_host: api_socket.clone(),
                api_socket_vmm: api_socket,
                vsock_uds_host: vsock_uds.clone(),
                vsock_uds_vmm: vsock_uds,
                rootfs_host: rootfs.clone(),
                rootfs_vmm: rootfs,
                scratch_host: scratch.clone(),
                scratch_vmm: scratch,
                workspace_host: workspace.clone(),
                workspace_vmm: workspace,
                kernel_staged_host: None,
                kernel_vmm_override: None,
            })
        }
    }

    /// Transfer ownership of chroot dirs and private staged assets to `jailer.uid:jailer.gid`.
    pub fn apply_jail_ownership(
        &self,
        jailer: &JailerConfig,
        has_scratch: bool,
        has_workspace: bool,
    ) -> Result<(), RuntimeError> {
        let Some(root) = &self.chroot_root else {
            return Ok(());
        };
        let uid = nix::unistd::Uid::from_raw(jailer.uid);
        let gid = nix::unistd::Gid::from_raw(jailer.gid);
        let needs_chown = nix::unistd::geteuid() != uid || nix::unistd::getegid() != gid;
        if needs_chown && !nix::unistd::geteuid().is_root() {
            return Err(RuntimeError::Backend(
                "jailed Firecracker privilege drop requires root or matching jailer UID/GID"
                    .to_owned(),
            ));
        }

        let mut targets = vec![
            root.join("run"),
            root.join("resources"),
            self.rootfs_host.clone(),
        ];
        if let Some(kernel) = &self.kernel_staged_host {
            targets.push(kernel.clone());
        }
        if has_scratch {
            targets.push(self.scratch_host.clone());
        }
        if has_workspace {
            targets.push(self.workspace_host.clone());
        }
        if needs_chown {
            for target in &targets {
                nix::unistd::chown(target, Some(uid), Some(gid)).map_err(|error| {
                    RuntimeError::io("chown Firecracker jail asset", std::io::Error::from(error))
                })?;
            }
        }
        Ok(())
    }

    /// Build the direct Firecracker or jailer invocation for this session.
    pub fn build_command(
        &self,
        config: &FirecrackerBackendConfig,
    ) -> Result<VmmCommand, RuntimeError> {
        let api_sock = path_str(&self.api_socket_vmm, "firecracker.api_socket")?;
        if let Some(jailer) = &config.jailer {
            build_jailer_command(self, config, jailer, api_sock)
        } else {
            Ok(VmmCommand {
                program: config.firecracker_bin.clone(),
                args: vec![
                    "--id".to_owned(),
                    self.vm_id.clone(),
                    "--api-sock".to_owned(),
                    api_sock.to_owned(),
                ],
            })
        }
    }

    /// Path to pass to Firecracker's `/boot-source` API (`kernel_image_path`).
    pub fn vmm_kernel_path(&self, host_kernel: &Path) -> Result<String, RuntimeError> {
        let path = self.kernel_vmm_override.as_deref().unwrap_or(host_kernel);
        Ok(path_str(path, "firecracker.kernel_image_path")?.to_owned())
    }
}

fn build_jailer_command(
    layout: &SessionLayout,
    config: &FirecrackerBackendConfig,
    jailer: &JailerConfig,
    api_sock_in_chroot: &str,
) -> Result<VmmCommand, RuntimeError> {
    let exec_file = path_str(&config.firecracker_bin, "firecracker.firecracker_bin")?;
    let chroot_base = config.state_dir.join("j");
    let chroot_base_str = path_str(&chroot_base, "firecracker.chroot_base")?;
    Ok(VmmCommand {
        program: jailer.jailer_bin.clone(),
        args: vec![
            "--id".to_owned(),
            layout.vm_id.clone(),
            "--exec-file".to_owned(),
            exec_file.to_owned(),
            "--uid".to_owned(),
            jailer.uid.to_string(),
            "--gid".to_owned(),
            jailer.gid.to_string(),
            "--chroot-base-dir".to_owned(),
            chroot_base_str.to_owned(),
            "--".to_owned(),
            "--api-sock".to_owned(),
            api_sock_in_chroot.to_owned(),
        ],
    })
}
