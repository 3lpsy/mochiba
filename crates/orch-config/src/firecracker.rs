use std::path::PathBuf;

pub use gatehouse_cli::FirecrackerBootMode;

/// Boot source mode for Firecracker microVM sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirecrackerBootSource {
    /// Pull and unpack a digest-pinned OCI container image into a private ext4 rootfs.
    OciImage {
        default_image: Option<String>,
        image_puller_bin: String,
        mkfs_ext4_bin: String,
    },
    /// Clone an operator-supplied base rootfs drive per session without mutating the base image.
    ByoDrive {
        rootfs_image_path: Option<PathBuf>,
        rootfs_image_sha256: Option<String>,
    },
}

impl FirecrackerBootSource {
    pub fn default_oci_image(&self) -> Option<&str> {
        match self {
            Self::OciImage { default_image, .. } => default_image.as_deref(),
            Self::ByoDrive { .. } => None,
        }
    }
}

/// Host-to-guest vsock CID allocation range and supervisor listening port.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirecrackerVsockConfig {
    pub cid_min: u32,
    pub cid_max: u32,
    pub supervisor_port: u32,
    pub port_forward_port: u32,
}

/// Optional TAP device provisioning settings for outbound Firecracker guest networking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FirecrackerTapNetworkConfig {
    pub tap_prefix: String,
    pub ip_helper_bin: String,
}

/// Resolved Firecracker microVM runtime settings.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct FirecrackerRuntimeConfig {
    pub firecracker_bin: PathBuf,
    pub jailer_bin: Option<PathBuf>,
    pub jailer_uid: Option<u32>,
    pub jailer_gid: Option<u32>,
    pub state_dir: PathBuf,
    pub kernel_image_path: Option<PathBuf>,
    pub kernel_image_sha256: Option<String>,
    pub boot_args: String,
    pub boot_source: FirecrackerBootSource,
    pub mkfs_ext4_bin: PathBuf,
    pub workspace_size_mib: u32,
    pub vcpu_count: u8,
    pub memory_mib: u32,
    pub rootfs_size_mib: u64,
    pub scratch_size_mib: Option<u64>,
    pub vsock: FirecrackerVsockConfig,
    pub network: Option<FirecrackerTapNetworkConfig>,
    pub is_network_isolation_enabled: bool,
    pub firewall_engine: crate::FirewallEngine,
    pub firewall_bin: Option<PathBuf>,
    pub is_guest_pty_enabled: bool,
    pub is_port_forward_enabled: bool,
    pub uid: u32,
    pub gid: u32,
    pub is_root_allowed: bool,
}
