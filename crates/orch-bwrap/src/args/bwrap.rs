use std::fmt;
use std::os::fd::RawFd;
use std::path::PathBuf;

use orch_runtime::{EnvironmentValue, LaunchSpec, NetworkPolicy, RuntimeError};
use zeroize::Zeroize;

use super::mounts::{
    encode_secret_env_nul, ensure_mount_targets_safe, path_str, push_ro_binds, push_spec_mounts,
    push_uds_bridge_mounts,
};
use crate::config::BwrapBackendConfig;

/// Bind specification for the zero-NIC UDS egress bridge inside the sandbox.
#[derive(Debug, Clone)]
pub(crate) struct UdsBridgeBindSpec {
    pub host_socket_dir: PathBuf,
    pub host_inbound_dir: Option<PathBuf>,
    pub bridge_executable: PathBuf,
    pub outbound_mappings: Vec<String>,
    pub inbound_mappings: Vec<String>,
}

/// Options controlling dynamic FDs and mode-specific flags for `bwrap`.
#[derive(Debug, Clone, Default)]
pub(crate) struct BwrapArgOptions {
    pub is_pty: bool,
    pub is_disable_userns_supported: bool,
    pub secret_args_fd: Option<RawFd>,
    pub seccomp_fd: Option<RawFd>,
    pub info_fd: Option<RawFd>,
    pub block_fd: Option<RawFd>,
    pub uds_bridge: Option<UdsBridgeBindSpec>,
    pub use_pasta: bool,
}

/// Deterministic `bwrap` command-line arguments plus zeroized secret `--args` payload.
pub(crate) struct BwrapInvocation {
    pub args: Vec<String>,
    pub secret_args_nul: Vec<u8>,
}

impl fmt::Debug for BwrapInvocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BwrapInvocation")
            .field("args", &self.args)
            .field("secret_args_nul_len", &self.secret_args_nul.len())
            .finish()
    }
}

impl Drop for BwrapInvocation {
    fn drop(&mut self) {
        self.secret_args_nul.zeroize();
    }
}

impl BwrapInvocation {
    pub(crate) fn into_args(mut self) -> Vec<String> {
        std::mem::take(&mut self.args)
    }
}

/// Build deterministic `bwrap` arguments for a validated `LaunchSpec`.
#[allow(clippy::too_many_lines)]
pub(crate) fn build_bwrap_args(
    config: &BwrapBackendConfig,
    spec: &LaunchSpec,
    options: &BwrapArgOptions,
) -> Result<BwrapInvocation, RuntimeError> {
    ensure_mount_targets_safe(&spec.mounts, &config.ro_bind_paths)?;
    let mut args = Vec::with_capacity(64);

    // Core rootless namespaces and base ephemeral filesystem.
    args.extend([
        "--unshare-user".to_owned(),
        "--unshare-pid".to_owned(),
        "--unshare-ipc".to_owned(),
        "--unshare-uts".to_owned(),
        "--hostname".to_owned(),
        "gatehouse".to_owned(),
        "--unshare-cgroup-try".to_owned(),
    ]);
    if options.use_pasta {
        // Map host UID/GID directly and omit --disable-userns so pasta can join the userns+netns;
        // seccomp blocks SYS_unshare inside the sandbox.
        let (uid, gid) = current_uid_gid();
        args.extend([
            "--uid".to_owned(),
            uid.to_string(),
            "--gid".to_owned(),
            gid.to_string(),
        ]);
    } else if options.is_disable_userns_supported {
        args.push("--disable-userns".to_owned());
    }
    args.push("--die-with-parent".to_owned());
    if !options.is_pty {
        args.push("--new-session".to_owned());
    }
    args.push("--clearenv".to_owned());

    let is_unshare_net = matches!(
        spec.network,
        NetworkPolicy::None | NetworkPolicy::Loopback | NetworkPolicy::Policy
    );
    if is_unshare_net {
        args.push("--unshare-net".to_owned());
    }

    args.extend([
        "--proc".to_owned(),
        "/proc".to_owned(),
        "--dev".to_owned(),
        "/dev".to_owned(),
        "--size".to_owned(),
        config.tmpfs_bytes().to_string(),
        "--tmpfs".to_owned(),
        "/tmp".to_owned(),
        "--dir".to_owned(),
        "/run".to_owned(),
        "--dir".to_owned(),
        "/var/tmp".to_owned(),
    ]);

    push_ro_binds(&mut args, config, is_unshare_net && !options.use_pasta)?;
    push_spec_mounts(&mut args, spec)?;
    if let Some(bridge) = &options.uds_bridge {
        push_uds_bridge_mounts(&mut args, bridge)?;
    }

    for (name, value) in spec.environment.iter() {
        if let EnvironmentValue::Plain(plain) = value {
            args.extend(["--setenv".to_owned(), name.to_owned(), plain.clone()]);
        }
    }

    let secret_args_nul = encode_secret_env_nul(&spec.environment);
    if !secret_args_nul.is_empty() {
        let fd = options.secret_args_fd.ok_or_else(|| {
            RuntimeError::Backend("secret environment requires a memfd --args descriptor".into())
        })?;
        args.extend(["--args".to_owned(), fd.to_string()]);
    }
    if let Some(fd) = options.seccomp_fd {
        args.extend(["--seccomp".to_owned(), fd.to_string()]);
    }
    if let Some(fd) = options.info_fd {
        args.extend(["--info-fd".to_owned(), fd.to_string()]);
    }
    if let Some(fd) = options.block_fd {
        args.extend(["--block-fd".to_owned(), fd.to_string()]);
    }

    args.push("--chdir".to_owned());
    args.push(path_str(&spec.working_directory, "working_directory")?.to_owned());
    args.push("--".to_owned());

    if let Some(bridge) = &options.uds_bridge {
        args.push("/run/mochiba-egress/net-bridge".to_owned());
        args.push("bwrap-net-bridge".to_owned());
        for mapping in &bridge.outbound_mappings {
            args.extend(["--outbound".to_owned(), mapping.clone()]);
        }
        for mapping in &bridge.inbound_mappings {
            args.extend(["--inbound".to_owned(), mapping.clone()]);
        }
        args.push("--".to_owned());
    }

    args.push(spec.executable.clone());
    args.extend(spec.arguments.iter().cloned());

    Ok(BwrapInvocation {
        args,
        secret_args_nul,
    })
}

fn current_uid_gid() -> (u32, u32) {
    #[cfg(unix)]
    {
        (
            nix::unistd::geteuid().as_raw(),
            nix::unistd::getegid().as_raw(),
        )
    }
    #[cfg(not(unix))]
    {
        (0, 0)
    }
}
