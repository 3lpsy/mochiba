use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use orch_runtime::RuntimeError;

/// Optional Firecracker jailer binary and unprivileged identity settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JailerConfig {
    pub jailer_bin: PathBuf,
    pub uid: u32,
    pub gid: u32,
}

/// Boot source strategy for Firecracker microVMs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BootSourceConfig {
    /// Pull and unpack a digest-pinned OCI container image into a private ext4 rootfs.
    OciImage {
        default_image: Option<String>,
        image_puller_bin: String,
        mkfs_ext4_bin: String,
    },
    /// Clone an operator-supplied base rootfs drive image into a private per-session drive.
    ByoDrive {
        rootfs_image_path: PathBuf,
        rootfs_image_sha256: Option<String>,
    },
}

/// Guest vsock CID allocation range and listening ports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VsockConfig {
    pub cid_min: u32,
    pub cid_max: u32,
    pub supervisor_port: u32,
    pub port_forward_port: u32,
}

impl Default for VsockConfig {
    fn default() -> Self {
        Self {
            cid_min: 100,
            cid_max: 65_535,
            supervisor_port: 5_200,
            port_forward_port: 5_201,
        }
    }
}

/// Optional host TAP provisioning settings for outbound guest networking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TapNetworkConfig {
    pub tap_prefix: String,
    pub ip_helper_bin: String,
}

/// Validated runtime configuration for `FirecrackerBackend`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct FirecrackerBackendConfig {
    pub firecracker_bin: PathBuf,
    pub jailer: Option<JailerConfig>,
    pub state_dir: PathBuf,
    pub kernel_image_path: PathBuf,
    pub kernel_image_sha256: Option<String>,
    pub boot_args: String,
    pub boot_source: BootSourceConfig,
    pub mkfs_ext4_bin: PathBuf,
    pub vcpu_count: u8,
    pub memory_mib: u32,
    pub rootfs_size_mib: u64,
    pub scratch_size_mib: Option<u64>,
    pub workspace_size_mib: u32,
    pub vsock: VsockConfig,
    pub network: Option<TapNetworkConfig>,
    pub is_network_isolation_enabled: bool,
    pub is_guest_pty_enabled: bool,
    pub is_port_forward_enabled: bool,
    pub is_root_allowed: bool,
    pub shutdown_grace: Duration,
    pub socket_ready_timeout: Duration,
}

impl FirecrackerBackendConfig {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        ensure_command_path(&self.firecracker_bin, "firecracker.firecracker_bin")?;
        if let Some(jailer) = &self.jailer {
            ensure_command_path(&jailer.jailer_bin, "firecracker.jailer_bin")?;
            ensure_clean_absolute(&self.firecracker_bin, "firecracker.firecracker_bin")?;
            if !self.is_root_allowed && (jailer.uid == 0 || jailer.gid == 0) {
                return Err(RuntimeError::invalid(
                    "firecracker.jailer_uid",
                    "root jailer identities require firecracker.allow_root",
                ));
            }
        }
        ensure_clean_absolute(&self.state_dir, "firecracker.state_dir")?;
        ensure_clean_absolute(&self.kernel_image_path, "firecracker.kernel_image_path")?;
        if let Some(digest) = &self.kernel_image_sha256 {
            ensure_sha256_hex(digest, "firecracker.kernel_image_sha256")?;
        }
        if self.boot_args.len() > 2_048 || self.boot_args.contains(['\0', '\r', '\n']) {
            return Err(RuntimeError::invalid(
                "firecracker.boot_args",
                "must be a single line under 2048 bytes without NUL",
            ));
        }
        if !(1..=32).contains(&self.vcpu_count) {
            return Err(RuntimeError::invalid(
                "firecracker.vcpu_count",
                "must be between 1 and 32",
            ));
        }
        if !(128..=65_536).contains(&self.memory_mib) {
            return Err(RuntimeError::invalid(
                "firecracker.memory_mib",
                "must be between 128 and 65536 MiB",
            ));
        }
        if !(64..=65_536).contains(&self.rootfs_size_mib) {
            return Err(RuntimeError::invalid(
                "firecracker.rootfs_size_mib",
                "must be between 64 and 65536 MiB",
            ));
        }
        if let Some(scratch) = self.scratch_size_mib
            && !(16..=65_536).contains(&scratch)
        {
            return Err(RuntimeError::invalid(
                "firecracker.scratch_size_mib",
                "must be between 16 and 65536 MiB",
            ));
        }
        ensure_command_path(&self.mkfs_ext4_bin, "firecracker.mkfs_ext4_bin")?;
        if !(16..=65_536).contains(&self.workspace_size_mib) {
            return Err(RuntimeError::invalid(
                "firecracker.workspace_size_mib",
                "must be between 16 and 65536 MiB",
            ));
        }
        if self.vsock.cid_min < 3 || self.vsock.cid_min > self.vsock.cid_max {
            return Err(RuntimeError::invalid(
                "firecracker.vsock",
                "CID range must start at 3 with cid_min <= cid_max",
            ));
        }
        if self.vsock.supervisor_port == 0 {
            return Err(RuntimeError::invalid(
                "firecracker.vsock.supervisor_port",
                "must be greater than zero",
            ));
        }
        if self.vsock.port_forward_port == 0
            || self.vsock.port_forward_port == self.vsock.supervisor_port
        {
            return Err(RuntimeError::invalid(
                "firecracker.vsock.port_forward_port",
                "must be greater than zero and distinct from supervisor_port",
            ));
        }
        if let Some(net) = &self.network {
            let valid_prefix = !net.tap_prefix.is_empty()
                && net.tap_prefix.len() <= 6
                && net
                    .tap_prefix
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
            if !valid_prefix {
                return Err(RuntimeError::invalid(
                    "firecracker.network.tap_prefix",
                    "must be 1-6 lowercase ASCII letters or digits",
                ));
            }
            ensure_command_str(&net.ip_helper_bin, "firecracker.network.ip_helper_bin")?;
        }
        if self.shutdown_grace.is_zero() || self.socket_ready_timeout.is_zero() {
            return Err(RuntimeError::invalid(
                "firecracker.timeouts",
                "timeouts must be greater than zero",
            ));
        }
        ensure_boot_source(&self.boot_source)
    }
}

fn ensure_boot_source(source: &BootSourceConfig) -> Result<(), RuntimeError> {
    match source {
        BootSourceConfig::OciImage {
            default_image,
            image_puller_bin,
            mkfs_ext4_bin,
        } => {
            if let Some(image) = default_image
                && orch_image_ref::ensure_digest_pinned(image).is_err()
            {
                return Err(RuntimeError::invalid(
                    "firecracker.default_image",
                    "must be pinned with an sha256 digest",
                ));
            }
            ensure_command_str(image_puller_bin, "firecracker.image_puller_bin")?;
            ensure_command_str(mkfs_ext4_bin, "firecracker.mkfs_ext4_bin")?;
        }
        BootSourceConfig::ByoDrive {
            rootfs_image_path,
            rootfs_image_sha256,
        } => {
            ensure_clean_absolute(rootfs_image_path, "firecracker.rootfs_image_path")?;
            if let Some(digest) = rootfs_image_sha256 {
                ensure_sha256_hex(digest, "firecracker.rootfs_image_sha256")?;
            }
        }
    }
    Ok(())
}

pub(crate) fn ensure_clean_absolute(path: &Path, field: &'static str) -> Result<(), RuntimeError> {
    let text = path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid(field, "must be valid UTF-8"))?;
    let has_traversal = path
        .components()
        .any(|component| matches!(component, Component::CurDir | Component::ParentDir));
    if !path.is_absolute() || text.len() > 4_096 || text.contains('\0') || has_traversal {
        return Err(RuntimeError::invalid(
            field,
            "must be a clean absolute path",
        ));
    }
    Ok(())
}

fn ensure_command_path(path: &Path, field: &'static str) -> Result<(), RuntimeError> {
    let text = path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid(field, "must be valid UTF-8"))?;
    ensure_command_str(text, field)
}

fn ensure_command_str(value: &str, field: &'static str) -> Result<(), RuntimeError> {
    if value.trim().is_empty() || value.len() > 4_096 || value.contains('\0') {
        return Err(RuntimeError::invalid(
            field,
            "must be a non-empty command name or path",
        ));
    }
    Ok(())
}

pub(crate) fn ensure_sha256_hex(value: &str, field: &'static str) -> Result<(), RuntimeError> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(RuntimeError::invalid(
            field,
            "must be a 64-character hexadecimal sha256 digest",
        ));
    }
    Ok(())
}
