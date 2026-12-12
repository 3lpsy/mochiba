use std::path::{Component, Path};

use gatehouse_wire::HarnessKind;

use crate::firecracker::{FirecrackerBootSource, FirecrackerRuntimeConfig};
use crate::{BackendSelection, ConfigError, OrchestratorConfig};

#[allow(clippy::too_many_lines)]
pub(crate) fn ensure_firecracker(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    let fc = &config.firecracker;
    ensure_command_path(&fc.firecracker_bin, "firecracker.firecracker_bin")?;
    if let Some(jailer) = &fc.jailer_bin {
        ensure_command_path(jailer, "firecracker.jailer_bin")?;
        ensure_clean_absolute(&fc.firecracker_bin, "firecracker.firecracker_bin")?;
        if fc.jailer_uid.is_none() || fc.jailer_gid.is_none() {
            return Err(ConfigError::field(
                "firecracker.jailer_uid",
                "jailer_uid and jailer_gid are required when jailer_bin is configured",
            ));
        }
        if !fc.is_root_allowed && (fc.jailer_uid == Some(0) || fc.jailer_gid == Some(0)) {
            return Err(ConfigError::field(
                "firecracker.jailer_uid",
                "root jailer identities require firecracker.allow_root",
            ));
        }
    }
    ensure_clean_absolute(&fc.state_dir, "firecracker.state_dir")?;
    if let Some(kernel) = &fc.kernel_image_path {
        ensure_clean_absolute(kernel, "firecracker.kernel_image_path")?;
    }
    if let Some(digest) = &fc.kernel_image_sha256 {
        ensure_sha256(digest, "firecracker.kernel_image_sha256")?;
    }
    if fc.boot_args.len() > 2_048 || fc.boot_args.contains(['\0', '\r', '\n']) {
        return Err(ConfigError::field(
            "firecracker.boot_args",
            "must be single-line ASCII/UTF-8 under 2048 bytes without NUL",
        ));
    }
    if !(1..=32).contains(&fc.vcpu_count) {
        return Err(ConfigError::field(
            "firecracker.vcpu_count",
            "must be between 1 and 32",
        ));
    }
    if !(128..=65_536).contains(&fc.memory_mib) {
        return Err(ConfigError::field(
            "firecracker.memory_mib",
            "must be between 128 and 65536 MiB",
        ));
    }
    if !(64..=65_536).contains(&fc.rootfs_size_mib) {
        return Err(ConfigError::field(
            "firecracker.rootfs_size_mib",
            "must be between 64 and 65536 MiB",
        ));
    }
    if let Some(scratch) = fc.scratch_size_mib
        && !(16..=65_536).contains(&scratch)
    {
        return Err(ConfigError::field(
            "firecracker.scratch_size_mib",
            "must be between 16 and 65536 MiB",
        ));
    }
    if fc.vsock.cid_min < 3 || fc.vsock.cid_min > fc.vsock.cid_max {
        return Err(ConfigError::field(
            "firecracker.vsock",
            "CID range must start at 3 or higher with cid_min <= cid_max",
        ));
    }
    if fc.vsock.supervisor_port == 0 {
        return Err(ConfigError::field(
            "firecracker.vsock_supervisor_port",
            "must be greater than zero",
        ));
    }
    if fc.vsock.port_forward_port == 0 || fc.vsock.port_forward_port == fc.vsock.supervisor_port {
        return Err(ConfigError::field(
            "firecracker.vsock_port_forward_port",
            "must be non-zero and distinct from vsock_supervisor_port",
        ));
    }
    if !(16..=65_536).contains(&fc.workspace_size_mib) {
        return Err(ConfigError::field(
            "firecracker.workspace_size_mib",
            "must be between 16 and 65536 MiB",
        ));
    }
    ensure_command_path(&fc.mkfs_ext4_bin, "firecracker.mkfs_ext4_bin")?;
    if let Some(bin) = &fc.firewall_bin {
        ensure_command_path(bin, "firecracker.firewall_bin")?;
    }
    if let Some(net) = &fc.network {
        let valid_prefix = !net.tap_prefix.is_empty()
            && net.tap_prefix.len() <= 6
            && net
                .tap_prefix
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
        if !valid_prefix {
            return Err(ConfigError::field(
                "firecracker.tap_prefix",
                "must be 1-6 lowercase ASCII letters or digits",
            ));
        }
        ensure_command_text(&net.ip_helper_bin, "firecracker.ip_helper_bin")?;
    }
    if !fc.is_root_allowed && (fc.uid == 0 || fc.gid == 0) {
        return Err(ConfigError::field(
            "firecracker.uid",
            "root guest identities require firecracker.allow_root",
        ));
    }
    ensure_boot_source(fc)?;
    if config.backend == BackendSelection::Firecracker {
        ensure_active_firecracker(config)?;
    }
    Ok(())
}

fn ensure_active_firecracker(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    let fc = &config.firecracker;
    if fc.kernel_image_path.is_none() {
        return Err(ConfigError::field(
            "firecracker.kernel_image_path",
            "is required when backend is firecracker",
        ));
    }
    if config.harnesses.opencode.harness.is_enabled && !fc.is_port_forward_enabled {
        return Err(ConfigError::field(
            "harness.opencode.enabled",
            "OpenCode requires firecracker.enable_port_forward = true",
        ));
    }
    match &fc.boot_source {
        FirecrackerBootSource::ByoDrive {
            rootfs_image_path, ..
        } => {
            if rootfs_image_path.is_none() {
                return Err(ConfigError::field(
                    "firecracker.rootfs_image_path",
                    "is required when Firecracker boot_mode is byo_drive",
                ));
            }
        }
        FirecrackerBootSource::OciImage { default_image, .. } => {
            for harness in HarnessKind::ALL {
                let Some(harness_cfg) = config.harnesses.builtin(harness) else {
                    continue;
                };
                if harness_cfg.is_enabled
                    && harness_cfg
                        .docker_image
                        .as_ref()
                        .or(default_image.as_ref())
                        .is_none()
                {
                    return Err(ConfigError::field(
                        "harness.image",
                        "every enabled Firecracker OCI harness requires a pinned image or firecracker.default_image",
                    ));
                }
            }
            for agent in config.acp.enabled_agents() {
                if agent.firecracker_image(fc).is_none() {
                    return Err(ConfigError::field(
                        "acp.agents.image",
                        "every enabled Firecracker OCI ACP agent requires a pinned image or firecracker.default_image",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn ensure_boot_source(fc: &FirecrackerRuntimeConfig) -> Result<(), ConfigError> {
    match &fc.boot_source {
        FirecrackerBootSource::OciImage {
            default_image,
            image_puller_bin,
            mkfs_ext4_bin,
        } => {
            if let Some(image) = default_image
                && orch_image_ref::ensure_digest_pinned(image).is_err()
            {
                return Err(ConfigError::field(
                    "firecracker.default_image",
                    "must be pinned with a sha256 digest",
                ));
            }
            ensure_command_text(image_puller_bin, "firecracker.image_puller_bin")?;
            ensure_command_text(mkfs_ext4_bin, "firecracker.mkfs_ext4_bin")?;
        }
        FirecrackerBootSource::ByoDrive {
            rootfs_image_path,
            rootfs_image_sha256,
        } => {
            if let Some(path) = rootfs_image_path {
                ensure_clean_absolute(path, "firecracker.rootfs_image_path")?;
            }
            if let Some(digest) = rootfs_image_sha256 {
                ensure_sha256(digest, "firecracker.rootfs_image_sha256")?;
            }
        }
    }
    Ok(())
}

fn ensure_command_path(path: &Path, field: &'static str) -> Result<(), ConfigError> {
    let text = path
        .to_str()
        .ok_or_else(|| ConfigError::field(field, "must be valid UTF-8"))?;
    ensure_command_text(text, field)
}

fn ensure_command_text(value: &str, field: &'static str) -> Result<(), ConfigError> {
    if value.trim().is_empty() || value.len() > 4_096 || value.contains('\0') {
        return Err(ConfigError::field(
            field,
            "must be a non-empty command name or path",
        ));
    }
    Ok(())
}

fn ensure_clean_absolute(path: &Path, field: &'static str) -> Result<(), ConfigError> {
    let text = path
        .to_str()
        .ok_or_else(|| ConfigError::field(field, "must be valid UTF-8"))?;
    let has_traversal = path
        .components()
        .any(|component| matches!(component, Component::CurDir | Component::ParentDir));
    if !path.is_absolute() || text.len() > 4_096 || text.contains('\0') || has_traversal {
        return Err(ConfigError::field(
            field,
            "must be a clean absolute path without traversal",
        ));
    }
    Ok(())
}

fn ensure_sha256(value: &str, field: &'static str) -> Result<(), ConfigError> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ConfigError::field(
            field,
            "must be a 64-character hexadecimal sha256 digest",
        ));
    }
    Ok(())
}
