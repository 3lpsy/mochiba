use std::path::{Path, PathBuf};

use orch_runtime::{EnvironmentValue, EnvironmentVariables, LaunchSpec, Mount, RuntimeError};

use super::bwrap::UdsBridgeBindSpec;
use crate::config::BwrapBackendConfig;

const RESERVED_MOUNT_ROOTS: &[&str] = &[
    "/proc",
    "/dev",
    "/tmp",
    "/run",
    "/var/tmp",
    "/run/mochiba-egress",
    "/run/mochiba-in",
];

const OPTIONAL_DEFAULT_RO_PATHS: &[&str] = &[
    "/lib",
    "/lib64",
    "/lib32",
    "/sbin",
    "/etc/ca-certificates",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/nsswitch.conf",
];

/// Encode secret environment variables as NUL-delimited `--setenv` pairs for `bwrap --args <fd>`.
pub(crate) fn encode_secret_env_nul(environment: &EnvironmentVariables) -> Vec<u8> {
    let mut payload = Vec::new();
    for (name, value) in environment.iter() {
        if let EnvironmentValue::Secret(secret) = value {
            payload.extend_from_slice(b"--setenv\0");
            payload.extend_from_slice(name.as_bytes());
            payload.push(0);
            payload.extend_from_slice(secret.expose_secret().as_bytes());
            payload.push(0);
        }
    }
    payload
}

/// Reject any mount whose target shadows or is shadowed by reserved roots or read-only binds.
pub(crate) fn ensure_mount_targets_safe(
    mounts: &[Mount],
    ro_bind_paths: &[PathBuf],
) -> Result<(), RuntimeError> {
    for mount in mounts {
        if mount.target == Path::new("/") {
            return Err(RuntimeError::invalid(
                "mounts.target",
                "must not mount over root /",
            ));
        }
        for reserved in RESERVED_MOUNT_ROOTS {
            let reserved_path = Path::new(reserved);
            if paths_overlap(&mount.target, reserved_path) {
                return Err(RuntimeError::invalid(
                    "mounts.target",
                    "must not overlap reserved sandbox paths (/proc, /dev, /tmp, /run, /var/tmp)",
                ));
            }
        }
        for ro_path in ro_bind_paths {
            if paths_overlap(&mount.target, ro_path) {
                return Err(RuntimeError::invalid(
                    "mounts.target",
                    "must not overlap configured bwrap.ro_bind_paths",
                ));
            }
        }
    }
    Ok(())
}

pub(super) fn push_ro_binds(
    args: &mut Vec<String>,
    config: &BwrapBackendConfig,
    omit_resolv_conf: bool,
) -> Result<(), RuntimeError> {
    for path in &config.ro_bind_paths {
        let text = path_str(path, "bwrap.ro_bind_paths")?;
        if omit_resolv_conf && path == Path::new("/etc/resolv.conf") {
            continue;
        }
        let flag = if OPTIONAL_DEFAULT_RO_PATHS.contains(&text) {
            "--ro-bind-try"
        } else {
            "--ro-bind"
        };
        args.extend([flag.to_owned(), text.to_owned(), text.to_owned()]);
    }
    Ok(())
}

pub(super) fn push_spec_mounts(
    args: &mut Vec<String>,
    spec: &LaunchSpec,
) -> Result<(), RuntimeError> {
    for mount in &spec.mounts {
        let source = path_str(&mount.source, "mounts.source")?;
        let target = path_str(&mount.target, "mounts.target")?;
        let flag = if mount.is_read_only {
            "--ro-bind"
        } else {
            "--bind"
        };
        args.extend([flag.to_owned(), source.to_owned(), target.to_owned()]);
    }
    Ok(())
}

pub(super) fn push_uds_bridge_mounts(
    args: &mut Vec<String>,
    bridge: &UdsBridgeBindSpec,
) -> Result<(), RuntimeError> {
    let sock_dir = path_str(&bridge.host_socket_dir, "bwrap.uds_socket_dir")?;
    let exe = path_str(&bridge.bridge_executable, "bwrap.net_bridge_executable")?;
    args.extend([
        "--dir".to_owned(),
        "/run/mochiba-egress".to_owned(),
        "--ro-bind".to_owned(),
        sock_dir.to_owned(),
        "/run/mochiba-egress".to_owned(),
        "--ro-bind".to_owned(),
        exe.to_owned(),
        "/run/mochiba-egress/net-bridge".to_owned(),
    ]);
    if let Some(inbound_dir) = &bridge.host_inbound_dir {
        let in_dir = path_str(inbound_dir, "bwrap.uds_inbound_dir")?;
        args.extend([
            "--dir".to_owned(),
            "/run/mochiba-in".to_owned(),
            "--bind".to_owned(),
            in_dir.to_owned(),
            "/run/mochiba-in".to_owned(),
        ]);
    }
    Ok(())
}

pub(super) fn path_str<'a>(path: &'a Path, field: &'static str) -> Result<&'a str, RuntimeError> {
    path.to_str()
        .ok_or_else(|| RuntimeError::invalid(field, "must be valid UTF-8"))
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    left == right || left.starts_with(right) || right.starts_with(left)
}
