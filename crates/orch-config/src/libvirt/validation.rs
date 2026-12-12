use std::path::{Component, Path};

use gatehouse_cli::{LibvirtImageSource, LibvirtSupervisorTransport};
use gatehouse_wire::HarnessKind;

use crate::{BackendSelection, ConfigError, OrchestratorConfig};

const MIN_MEMORY_BYTES: u64 = 128 * 1024 * 1024;
const MAX_MEMORY_BYTES: u64 = 256 * 1024 * 1024 * 1024;
const MIN_DISK_BYTES: u64 = 64 * 1024 * 1024;
const MAX_DISK_BYTES: u64 = 1024 * 1024 * 1024 * 1024;

pub(crate) fn ensure_libvirt(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    let lv = &config.libvirt;
    if !is_valid_connection_uri(&lv.connection_uri) {
        return Err(ConfigError::field(
            "libvirt.connection_uri",
            "must be a valid qemu libvirt URI",
        ));
    }
    ensure_clean_path(&lv.state_directory, "libvirt.state_directory")?;
    ensure_clean_path(&lv.supervisor_socket_dir, "libvirt.supervisor_socket_dir")?;
    if !is_valid_identifier(&lv.network) {
        return Err(ConfigError::field(
            "libvirt.network",
            "must be an ASCII libvirt network name up to 63 bytes",
        ));
    }
    if let Some(filter) = &lv.nwfilter
        && !is_valid_identifier(filter)
    {
        return Err(ConfigError::field(
            "libvirt.nwfilter",
            "must be an ASCII libvirt nwfilter name up to 63 bytes",
        ));
    }
    if !(1..=64).contains(&lv.vcpus)
        || !(MIN_MEMORY_BYTES..=MAX_MEMORY_BYTES).contains(&lv.memory_bytes)
        || !(MIN_DISK_BYTES..=MAX_DISK_BYTES).contains(&lv.disk_bytes)
    {
        return Err(ConfigError::field(
            "libvirt",
            "vcpus, memory_bytes, and disk_bytes must be within supported bounds",
        ));
    }
    if !lv.is_root_allowed && (lv.uid == 0 || lv.gid == 0) {
        return Err(ConfigError::field(
            "libvirt.uid",
            "root libvirt guest identities require libvirt.allow_root",
        ));
    }
    if lv.kernel_cmdline.len() > 2_048 || lv.kernel_cmdline.chars().any(char::is_control) {
        return Err(ConfigError::field(
            "libvirt.kernel_cmdline",
            "must be single-line text up to 2048 bytes",
        ));
    }
    for (field, executable) in [
        ("libvirt.virsh_executable", &lv.virsh_executable),
        ("libvirt.qemu_img_executable", &lv.qemu_img_executable),
        ("libvirt.oci_tool_executable", &lv.oci_tool_executable),
        ("libvirt.mkfs_ext4_executable", &lv.mkfs_ext4_executable),
        ("libvirt.seed_tool_executable", &lv.seed_tool_executable),
    ] {
        if executable.trim().is_empty() || executable.len() > 4_096 || executable.contains('\0') {
            return Err(ConfigError::field(
                field,
                "must be a non-empty command name",
            ));
        }
    }
    for (field, path) in [
        ("libvirt.base_disk_image", &lv.base_disk_image),
        ("libvirt.kernel_path", &lv.kernel_path),
        ("libvirt.initrd_path", &lv.initrd_path),
    ] {
        if let Some(path) = path {
            ensure_clean_path(path, field)?;
        }
    }
    if let Some(image) = &lv.default_image
        && orch_image_ref::ensure_digest_pinned(image).is_err()
    {
        return Err(ConfigError::field(
            "libvirt.default_image",
            "must be pinned with a sha256 digest",
        ));
    }
    if config.backend == BackendSelection::Libvirt {
        ensure_active_libvirt_sources(config)?;
    }
    Ok(())
}

fn ensure_active_libvirt_sources(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    let lv = &config.libvirt;
    if lv.supervisor_transport == LibvirtSupervisorTransport::Vsock {
        return Err(ConfigError::field(
            "libvirt.supervisor_transport",
            "vsock supervisor transport is not yet supported by this orchestrator",
        ));
    }
    if config.harnesses.opencode.harness.is_enabled && !lv.is_port_forward_enabled {
        return Err(ConfigError::field(
            "harness.opencode.enabled",
            "OpenCode requires libvirt.enable_port_forward = true",
        ));
    }
    match lv.image_source {
        LibvirtImageSource::OciContainer => {
            if lv.kernel_path.is_none() {
                return Err(ConfigError::field(
                    "libvirt.kernel_path",
                    "OCI container image mode requires a configured guest kernel path",
                ));
            }
            for harness in HarnessKind::ALL {
                let Some(harness_config) = config.harnesses.builtin(harness) else {
                    continue;
                };
                if harness_config.is_enabled
                    && harness_config
                        .docker_image
                        .as_ref()
                        .or(lv.default_image.as_ref())
                        .is_none()
                {
                    return Err(ConfigError::field(
                        "harness.image",
                        "every enabled libvirt OCI harness requires a pinned image",
                    ));
                }
            }
            for agent in config.acp.enabled_agents() {
                if agent.libvirt_image(lv).is_none() {
                    return Err(ConfigError::field(
                        "acp.agents.image",
                        "every enabled libvirt OCI ACP agent requires a pinned image",
                    ));
                }
            }
        }
        LibvirtImageSource::VmDisk => {
            if lv.base_disk_image.is_none() && lv.default_image.is_none() {
                return Err(ConfigError::field(
                    "libvirt.base_disk_image",
                    "VM disk mode requires libvirt.base_disk_image or libvirt.default_image",
                ));
            }
        }
    }
    Ok(())
}

fn is_valid_connection_uri(uri: &str) -> bool {
    matches!(
        uri,
        "qemu:///system" | "qemu:///session" | "qemu+unix:///system" | "qemu+unix:///session"
    )
}

fn is_valid_identifier(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 63
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

fn ensure_clean_path(path: &Path, field: &'static str) -> Result<(), ConfigError> {
    if !path.is_absolute()
        || path.parent().is_none()
        || path
            .components()
            .any(|component| !matches!(component, Component::RootDir | Component::Normal(_)))
    {
        return Err(ConfigError::field(field, "must be a clean absolute path"));
    }
    Ok(())
}
