use std::path::PathBuf;

use super::model::FirecrackerPartial;
use crate::ConfigError;

pub(crate) fn from_env(
    read_str: &impl Fn(&'static str) -> Result<Option<String>, ConfigError>,
    read_path: &impl Fn(&'static str) -> Result<Option<PathBuf>, ConfigError>,
) -> Result<FirecrackerPartial, ConfigError> {
    macro_rules! parse_env {
        ($name:literal) => {
            parse_opt(read_str($name)?, $name)?
        };
    }
    Ok(FirecrackerPartial {
        firecracker_bin: read_path("GATEHOUSE_ORCH_FIRECRACKER_BIN")?,
        jailer_bin: read_path("GATEHOUSE_ORCH_FIRECRACKER_JAILER_BIN")?,
        jailer_uid: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_JAILER_UID"),
        jailer_gid: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_JAILER_GID"),
        state_dir: read_path("GATEHOUSE_ORCH_FIRECRACKER_STATE_DIR")?,
        boot_mode: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_BOOT_MODE"),
        kernel_image_path: read_path("GATEHOUSE_ORCH_FIRECRACKER_KERNEL_IMAGE_PATH")?,
        kernel_image_sha256: read_str("GATEHOUSE_ORCH_FIRECRACKER_KERNEL_IMAGE_SHA256")?,
        boot_args: read_str("GATEHOUSE_ORCH_FIRECRACKER_BOOT_ARGS")?,
        default_image: read_str("GATEHOUSE_ORCH_FIRECRACKER_DEFAULT_IMAGE")?,
        image_puller_bin: read_str("GATEHOUSE_ORCH_FIRECRACKER_IMAGE_PULLER_BIN")?,
        mkfs_ext4_bin: read_str("GATEHOUSE_ORCH_FIRECRACKER_MKFS_EXT4_BIN")?,
        rootfs_image_path: read_path("GATEHOUSE_ORCH_FIRECRACKER_ROOTFS_IMAGE_PATH")?,
        rootfs_image_sha256: read_str("GATEHOUSE_ORCH_FIRECRACKER_ROOTFS_IMAGE_SHA256")?,
        vcpu_count: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_VCPU_COUNT"),
        memory_mib: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_MEMORY_MIB"),
        rootfs_size_mib: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_ROOTFS_SIZE_MIB"),
        scratch_size_mib: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_SCRATCH_SIZE_MIB"),
        workspace_size_mib: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_WORKSPACE_SIZE_MIB"),
        vsock_cid_min: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_VSOCK_CID_MIN"),
        vsock_cid_max: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_VSOCK_CID_MAX"),
        vsock_supervisor_port: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_VSOCK_SUPERVISOR_PORT"),
        vsock_port_forward_port: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_VSOCK_PORT_FORWARD_PORT"),
        network_enabled: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_NETWORK_ENABLED"),
        network_isolation_enabled: parse_env!(
            "GATEHOUSE_ORCH_FIRECRACKER_NETWORK_ISOLATION_ENABLED"
        ),
        firewall_engine: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_FIREWALL_ENGINE"),
        firewall_bin: read_path("GATEHOUSE_ORCH_FIRECRACKER_FIREWALL_BIN")?,
        enable_guest_pty: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_ENABLE_GUEST_PTY"),
        enable_port_forward: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_ENABLE_PORT_FORWARD"),
        tap_prefix: read_str("GATEHOUSE_ORCH_FIRECRACKER_TAP_PREFIX")?,
        ip_helper_bin: read_str("GATEHOUSE_ORCH_FIRECRACKER_IP_HELPER_BIN")?,
        uid: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_UID"),
        gid: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_GID"),
        allow_root: parse_env!("GATEHOUSE_ORCH_FIRECRACKER_ALLOW_ROOT"),
    })
}

fn parse_opt<T: std::str::FromStr>(
    value: Option<String>,
    name: &'static str,
) -> Result<Option<T>, ConfigError> {
    value
        .map(|text| {
            text.parse()
                .map_err(|_| ConfigError::variable(name, "has an invalid value"))
        })
        .transpose()
}
