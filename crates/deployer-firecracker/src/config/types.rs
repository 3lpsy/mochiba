use std::net::Ipv4Addr;
use std::path::PathBuf;

use deployer::DeployError;
use serde::Deserialize;

pub(super) const DEFAULT_BOOT_ARGS: &str =
    "console=ttyS0 reboot=k panic=1 pci=off root=/dev/vda rw";
pub(super) const DEFAULT_ROOTFS_SIZE_MIB: u32 = 4_096;

/// Optional Firecracker jailer settings for unprivileged chroot execution.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirecrackerJailerConfig {
    pub bin: PathBuf,
    pub uid: u32,
    pub gid: u32,
    #[serde(default)]
    pub allow_root: bool,
}

/// Static IPv4 address pool allocated per microVM and passed via kernel `ip=` boot args.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirecrackerStaticIpv4Config {
    pub subnet_cidr: String,
    pub gateway_ip: Ipv4Addr,
    #[serde(default)]
    pub dns_servers: Vec<Ipv4Addr>,
}

/// Host TAP and guest IPv4 networking settings for Firecracker worker microVMs.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirecrackerNetworkConfig {
    pub tap_prefix: String,
    #[serde(default)]
    pub bridge: Option<String>,
    #[serde(default)]
    pub static_ipv4: Option<FirecrackerStaticIpv4Config>,
}

/// Configuration for provisioning on-demand worker microVMs with Firecracker.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirecrackerConfig {
    pub firecracker_bin: PathBuf,
    pub state_dir: PathBuf,
    #[serde(default)]
    pub jailer: Option<FirecrackerJailerConfig>,
    pub kernel_image_path: PathBuf,
    #[serde(default)]
    pub kernel_image_sha256: Option<String>,
    #[serde(default)]
    pub boot_args: Option<String>,
    /// Digest-pinned OCI container image (mutually exclusive with `rootfs_image_path`).
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub rootfs_size_mib: Option<u32>,
    /// Host path to a BYO ext4 rootfs image (mutually exclusive with `image`).
    #[serde(default)]
    pub rootfs_image_path: Option<PathBuf>,
    #[serde(default)]
    pub rootfs_image_sha256: Option<String>,
    pub vcpus: u8,
    pub memory_mib: u32,
    pub network: FirecrackerNetworkConfig,
    #[serde(default)]
    pub ip_helper_bin: Option<PathBuf>,
    #[serde(default)]
    pub oras_bin: Option<PathBuf>,
    #[serde(default)]
    pub mkfs_ext4_bin: Option<PathBuf>,
}

/// Validated IPv4 CIDR subnet with host-iteration support.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ParsedSubnet {
    pub(crate) network: u32,
    pub(crate) broadcast: u32,
    pub(crate) mask: Ipv4Addr,
}

impl ParsedSubnet {
    pub(crate) fn parse(cidr: &str) -> Result<Self, DeployError> {
        let (addr_str, prefix_str) = cidr.split_once('/').ok_or(DeployError::Invalid)?;
        let addr: Ipv4Addr = addr_str.parse().map_err(|_| DeployError::Invalid)?;
        let prefix: u8 = prefix_str.parse().map_err(|_| DeployError::Invalid)?;
        if !(16..=30).contains(&prefix) {
            return Err(DeployError::Invalid);
        }
        let mask_u32 = (!0_u32) << (32 - u32::from(prefix));
        let network = u32::from(addr) & mask_u32;
        let broadcast = network | !mask_u32;
        Ok(Self {
            network,
            broadcast,
            mask: Ipv4Addr::from(mask_u32),
        })
    }

    pub(crate) fn is_usable_host(self, ip: Ipv4Addr) -> bool {
        let raw = u32::from(ip);
        raw > self.network && raw < self.broadcast
    }

    pub(crate) fn host_ips(self, gateway: Ipv4Addr) -> impl Iterator<Item = Ipv4Addr> {
        let gw = u32::from(gateway);
        ((self.network + 1)..self.broadcast)
            .filter(move |raw| *raw != gw)
            .map(Ipv4Addr::from)
    }
}

impl FirecrackerConfig {
    pub(crate) const fn is_oci_mode(&self) -> bool {
        self.image.is_some()
    }

    pub(crate) fn effective_rootfs_size_mib(&self) -> u32 {
        self.rootfs_size_mib.unwrap_or(DEFAULT_ROOTFS_SIZE_MIB)
    }

    pub(crate) fn dns_servers(&self) -> &[Ipv4Addr] {
        self.network
            .static_ipv4
            .as_ref()
            .map_or(&[], |cfg| cfg.dns_servers.as_slice())
    }

    pub(crate) fn ip_helper_bin(&self) -> PathBuf {
        self.ip_helper_bin
            .clone()
            .unwrap_or_else(|| PathBuf::from("ip"))
    }

    pub(crate) fn oras_bin(&self) -> PathBuf {
        self.oras_bin
            .clone()
            .unwrap_or_else(|| PathBuf::from("oras"))
    }

    pub(crate) fn mkfs_ext4_bin(&self) -> PathBuf {
        self.mkfs_ext4_bin
            .clone()
            .unwrap_or_else(|| PathBuf::from("mkfs.ext4"))
    }
}
