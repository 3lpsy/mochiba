use std::ffi::OsString;
use std::fs;
use std::path::Path;

use orch_runtime::{LaunchSpec, NetworkPolicy, ResourceLimits, RuntimeError, RuntimeIdentity};

use crate::DockerBackendConfig;

pub(crate) struct CreateCommand {
    pub args: Vec<OsString>,
}

impl CreateCommand {
    pub(crate) fn build(
        config: &DockerBackendConfig,
        kind: orch_runtime::BackendKind,
        name: &str,
        spec: &LaunchSpec,
        env_file: Option<&Path>,
        network_override: Option<&str>,
    ) -> Result<Self, RuntimeError> {
        let image = spec
            .container_image
            .as_ref()
            .ok_or_else(|| RuntimeError::invalid("container_image", "is required"))?;
        let (uid, gid) = match spec.identity {
            RuntimeIdentity::Unix { uid, gid, .. } => (uid, gid),
            RuntimeIdentity::Current => {
                return Err(RuntimeError::invalid(
                    "identity",
                    "Docker sessions require an explicit UID and GID",
                ));
            }
        };
        let limits = merge_limits(&config.default_limits, &spec.resource_limits);
        let runtime_label = match kind {
            orch_runtime::BackendKind::Podman => "podman",
            _ => "docker",
        };
        let mut args = strings([
            "create",
            "--name",
            name,
            "--interactive",
            "--rm",
            "--cap-drop=ALL",
            "--security-opt=no-new-privileges:true",
            "--read-only",
            "--label",
            "app.kubernetes.io/managed-by=gatehouse",
        ]);
        args.push("--label".into());
        args.push(format!("mochiba.dev/runtime={runtime_label}").into());
        args.push("--label".into());
        args.push(format!("mochiba.dev/session={name}").into());
        args.push("--user".into());
        args.push(format!("{uid}:{gid}").into());
        args.push("--workdir".into());
        args.push(spec.working_directory.as_os_str().to_owned());
        args.push("--tmpfs".into());
        args.push(
            format!(
                "/tmp:rw,noexec,nosuid,nodev,size={},mode=1777",
                config.tmpfs_bytes
            )
            .into(),
        );
        apply_network(&mut args, config, spec, network_override)?;
        apply_limits(&mut args, &limits);
        if let Some(path) = env_file {
            args.push("--env-file".into());
            args.push(path.as_os_str().to_owned());
        }
        for mount in &spec.mounts {
            let source = fs::canonicalize(&mount.source)
                .map_err(|error| RuntimeError::io("canonicalize Docker mount", error))?;
            if !source.is_dir() {
                return Err(RuntimeError::invalid(
                    "mounts.source",
                    "harness bind mounts must be directories",
                ));
            }
            if is_engine_socket(&source) || is_engine_socket(&mount.target) {
                return Err(RuntimeError::invalid(
                    "mounts",
                    "container-engine sockets must never enter a harness container",
                ));
            }
            args.push("--mount".into());
            let source = mount_path(&source, "mounts.source")?;
            let target = mount_path(&mount.target, "mounts.target")?;
            args.push(
                format!(
                    "type=bind,src={},dst={}{}",
                    source,
                    target,
                    if mount.is_read_only { ",readonly" } else { "" }
                )
                .into(),
            );
        }
        for port in &spec.published_ports {
            args.push("--publish".into());
            args.push(format!("127.0.0.1::{}", port.container_port).into());
        }
        args.push(image.into());
        args.push(spec.executable.as_str().into());
        args.extend(spec.arguments.iter().map(OsString::from));
        Ok(Self { args })
    }
}

fn mount_path<'a>(path: &'a Path, field: &'static str) -> Result<&'a str, RuntimeError> {
    let path = path
        .to_str()
        .ok_or_else(|| RuntimeError::invalid(field, "must be valid UTF-8"))?;
    if path.contains([',', '\r', '\n', '\0']) {
        return Err(RuntimeError::invalid(
            field,
            "contains a character unsupported by Docker mount syntax",
        ));
    }
    Ok(path)
}

fn is_engine_socket(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name == "docker.sock" || name == "podman.sock" || name == "containerd.sock"
    })
}

fn strings<const N: usize>(values: [&str; N]) -> Vec<OsString> {
    values.into_iter().map(OsString::from).collect()
}

fn apply_network(
    args: &mut Vec<OsString>,
    config: &DockerBackendConfig,
    spec: &LaunchSpec,
    network_override: Option<&str>,
) -> Result<(), RuntimeError> {
    let network = if let Some(isolated) = network_override {
        isolated
    } else {
        match spec.network {
            NetworkPolicy::None if spec.published_ports.is_empty() => "none",
            NetworkPolicy::None => {
                return Err(RuntimeError::invalid(
                    "published_ports",
                    "cannot publish a port when networking is disabled",
                ));
            }
            NetworkPolicy::Loopback => {
                return Err(RuntimeError::Unsupported(
                    "Docker loopback-only network policy",
                ));
            }
            NetworkPolicy::Policy => {
                return Err(RuntimeError::Unsupported(
                    "Docker policy network without isolated bridge enforcer",
                ));
            }
            NetworkPolicy::Outbound => &config.outbound_network,
        }
    };
    args.push("--network".into());
    args.push(network.into());
    if spec.network == NetworkPolicy::Policy
        && let Some(isolation) = &spec.network_isolation
    {
        if isolation.dns_servers.is_empty() {
            // Override host resolvers with unroutable container loopback so embedded DNS cannot exfiltrate.
            args.push("--dns".into());
            args.push("127.0.0.1".into());
        } else {
            for dns in &isolation.dns_servers {
                args.push("--dns".into());
                args.push(dns.to_string().into());
            }
        }
    }
    Ok(())
}

fn merge_limits(defaults: &ResourceLimits, requested: &ResourceLimits) -> ResourceLimits {
    ResourceLimits {
        memory_bytes: requested.memory_bytes.or(defaults.memory_bytes),
        cpu_cores: requested.cpu_cores.or(defaults.cpu_cores),
        pids: requested.pids.or(defaults.pids),
    }
}

fn apply_limits(args: &mut Vec<OsString>, limits: &ResourceLimits) {
    if let Some(memory_bytes) = limits.memory_bytes {
        args.push("--memory".into());
        args.push(memory_bytes.to_string().into());
    }
    if let Some(cpu_cores) = limits.cpu_cores {
        args.push("--cpus".into());
        args.push(cpu_cores.to_string().into());
    }
    if let Some(pids) = limits.pids {
        args.push("--pids-limit".into());
        args.push(pids.to_string().into());
    }
}
