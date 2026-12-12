use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use crate::ConfigArgs;
use crate::firecracker::{
    FirecrackerBootMode, FirecrackerBootSource, FirecrackerRuntimeConfig,
    FirecrackerTapNetworkConfig, FirecrackerVsockConfig,
};

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct FirecrackerPartial {
    pub firecracker_bin: Option<PathBuf>,
    pub jailer_bin: Option<PathBuf>,
    pub jailer_uid: Option<u32>,
    pub jailer_gid: Option<u32>,
    pub state_dir: Option<PathBuf>,
    pub boot_mode: Option<FirecrackerBootMode>,
    pub kernel_image_path: Option<PathBuf>,
    pub kernel_image_sha256: Option<String>,
    pub boot_args: Option<String>,
    pub default_image: Option<String>,
    pub image_puller_bin: Option<String>,
    pub mkfs_ext4_bin: Option<String>,
    pub rootfs_image_path: Option<PathBuf>,
    pub rootfs_image_sha256: Option<String>,
    pub vcpu_count: Option<u8>,
    pub memory_mib: Option<u32>,
    pub rootfs_size_mib: Option<u64>,
    pub scratch_size_mib: Option<u64>,
    pub workspace_size_mib: Option<u32>,
    pub vsock_cid_min: Option<u32>,
    pub vsock_cid_max: Option<u32>,
    pub vsock_supervisor_port: Option<u32>,
    pub vsock_port_forward_port: Option<u32>,
    pub network_enabled: Option<bool>,
    pub network_isolation_enabled: Option<bool>,
    pub firewall_engine: Option<crate::FirewallEngine>,
    pub firewall_bin: Option<PathBuf>,
    pub enable_guest_pty: Option<bool>,
    pub enable_port_forward: Option<bool>,
    pub tap_prefix: Option<String>,
    pub ip_helper_bin: Option<String>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub allow_root: Option<bool>,
}

impl FirecrackerPartial {
    pub fn merge(&mut self, higher: Self) {
        macro_rules! replace {
            ($($field:ident),+ $(,)?) => {
                $(if higher.$field.is_some() { self.$field = higher.$field; })+
            };
        }
        replace!(
            firecracker_bin,
            jailer_bin,
            jailer_uid,
            jailer_gid,
            state_dir,
            boot_mode,
            kernel_image_path,
            kernel_image_sha256,
            boot_args,
            default_image,
            image_puller_bin,
            mkfs_ext4_bin,
            rootfs_image_path,
            rootfs_image_sha256,
            vcpu_count,
            memory_mib,
            rootfs_size_mib,
            scratch_size_mib,
            workspace_size_mib,
            vsock_cid_min,
            vsock_cid_max,
            vsock_supervisor_port,
            vsock_port_forward_port,
            network_enabled,
            network_isolation_enabled,
            firewall_engine,
            firewall_bin,
            enable_guest_pty,
            enable_port_forward,
            tap_prefix,
            ip_helper_bin,
            uid,
            gid,
            allow_root,
        );
    }

    pub fn absolutize_paths(&mut self, base: &Path) {
        for path in [
            &mut self.state_dir,
            &mut self.kernel_image_path,
            &mut self.rootfs_image_path,
        ]
        .into_iter()
        .flatten()
        {
            *path = normalize_absolute(base, path);
        }
        // Only absolutize binary paths that explicitly contain a path separator.
        for path in [&mut self.firecracker_bin, &mut self.jailer_bin]
            .into_iter()
            .flatten()
        {
            if path.components().count() > 1 {
                *path = normalize_absolute(base, path);
            }
        }
    }

    pub fn from_args(args: &ConfigArgs) -> Self {
        Self {
            firecracker_bin: args.firecracker_bin.clone(),
            jailer_bin: args.firecracker_jailer_bin.clone(),
            jailer_uid: args.firecracker_jailer_uid,
            jailer_gid: args.firecracker_jailer_gid,
            state_dir: args.firecracker_state_dir.clone(),
            boot_mode: args.firecracker_boot_mode,
            kernel_image_path: args.firecracker_kernel_image_path.clone(),
            kernel_image_sha256: args.firecracker_kernel_image_sha256.clone(),
            boot_args: args.firecracker_boot_args.clone(),
            default_image: args.firecracker_default_image.clone(),
            image_puller_bin: args.firecracker_image_puller_bin.clone(),
            mkfs_ext4_bin: args.firecracker_mkfs_ext4_bin.clone(),
            rootfs_image_path: args.firecracker_rootfs_image_path.clone(),
            rootfs_image_sha256: args.firecracker_rootfs_image_sha256.clone(),
            vcpu_count: args.firecracker_vcpu_count,
            memory_mib: args.firecracker_memory_mib,
            rootfs_size_mib: args.firecracker_rootfs_size_mib,
            scratch_size_mib: args.firecracker_scratch_size_mib,
            workspace_size_mib: None,
            vsock_cid_min: args.firecracker_vsock_cid_min,
            vsock_cid_max: args.firecracker_vsock_cid_max,
            vsock_supervisor_port: args.firecracker_vsock_supervisor_port,
            vsock_port_forward_port: None,
            network_enabled: args.firecracker_network_enabled,
            network_isolation_enabled: None,
            firewall_engine: None,
            firewall_bin: None,
            enable_guest_pty: None,
            enable_port_forward: None,
            tap_prefix: args.firecracker_tap_prefix.clone(),
            ip_helper_bin: args.firecracker_ip_helper_bin.clone(),
            uid: args.firecracker_uid,
            gid: args.firecracker_gid,
            allow_root: args.firecracker_allow_root,
        }
    }

    pub fn resolve(self, data_dir: &Path) -> FirecrackerRuntimeConfig {
        let mode = self.boot_mode.unwrap_or_else(|| {
            if self.rootfs_image_path.is_some() && self.default_image.is_none() {
                FirecrackerBootMode::ByoDrive
            } else {
                FirecrackerBootMode::OciImage
            }
        });
        let mkfs_ext4 = self.mkfs_ext4_bin.unwrap_or_else(|| "mkfs.ext4".to_owned());
        let boot_source = match mode {
            FirecrackerBootMode::OciImage => FirecrackerBootSource::OciImage {
                default_image: self.default_image,
                image_puller_bin: self.image_puller_bin.unwrap_or_else(|| "podman".to_owned()),
                mkfs_ext4_bin: mkfs_ext4.clone(),
            },
            FirecrackerBootMode::ByoDrive => FirecrackerBootSource::ByoDrive {
                rootfs_image_path: self.rootfs_image_path,
                rootfs_image_sha256: self.rootfs_image_sha256,
            },
        };
        let network = self
            .network_enabled
            .unwrap_or(false)
            .then(|| FirecrackerTapNetworkConfig {
                tap_prefix: self.tap_prefix.unwrap_or_else(|| "ghfc".to_owned()),
                ip_helper_bin: self.ip_helper_bin.unwrap_or_else(|| "ip".to_owned()),
            });
        FirecrackerRuntimeConfig {
            firecracker_bin: self
                .firecracker_bin
                .unwrap_or_else(|| PathBuf::from("firecracker")),
            jailer_bin: self.jailer_bin,
            jailer_uid: self.jailer_uid,
            jailer_gid: self.jailer_gid,
            state_dir: self
                .state_dir
                .unwrap_or_else(|| normalize_absolute(data_dir, Path::new("firecracker"))),
            kernel_image_path: self.kernel_image_path,
            kernel_image_sha256: self.kernel_image_sha256,
            boot_args: self
                .boot_args
                .unwrap_or_else(|| "console=ttyS0 reboot=k panic=1 pci=off".to_owned()),
            boot_source,
            mkfs_ext4_bin: PathBuf::from(mkfs_ext4),
            workspace_size_mib: self.workspace_size_mib.unwrap_or(1_024),
            vcpu_count: self.vcpu_count.unwrap_or(2),
            memory_mib: self.memory_mib.unwrap_or(2_048),
            rootfs_size_mib: self.rootfs_size_mib.unwrap_or(4_096),
            scratch_size_mib: self.scratch_size_mib,
            vsock: FirecrackerVsockConfig {
                cid_min: self.vsock_cid_min.unwrap_or(100),
                cid_max: self.vsock_cid_max.unwrap_or(65_535),
                supervisor_port: self.vsock_supervisor_port.unwrap_or(5_200),
                port_forward_port: self.vsock_port_forward_port.unwrap_or(5_201),
            },
            network,
            is_network_isolation_enabled: self.network_isolation_enabled.unwrap_or(false),
            firewall_engine: self.firewall_engine.unwrap_or_default(),
            firewall_bin: self.firewall_bin,
            is_guest_pty_enabled: self.enable_guest_pty.unwrap_or(true),
            is_port_forward_enabled: self.enable_port_forward.unwrap_or(true),
            uid: self.uid.unwrap_or(10_001),
            gid: self.gid.unwrap_or(10_001),
            is_root_allowed: self.allow_root.unwrap_or(false),
        }
    }
}

/// Join a relative path onto `base` and lexically collapse `.` and `..` without touching the filesystem.
/// Explicitly-provided absolute paths with `..` are left uncollapsed so validation rejects traversal.
pub(crate) fn normalize_absolute(base: &Path, path: &Path) -> PathBuf {
    if path.as_os_str().is_empty() || path.is_absolute() {
        return path.to_path_buf();
    }
    let joined = base.join(path);
    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component);
                }
            }
            other => normalized.push(other),
        }
    }
    normalized
}
