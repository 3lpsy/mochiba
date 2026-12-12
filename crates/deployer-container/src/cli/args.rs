use std::ffi::OsString;
use std::path::Path;

use deployer::Bootstrap;
use uuid::Uuid;

use crate::config::{ContainerDeployConfig, ContainerEngine};

pub(crate) const LEASE_LABEL: &str = "mochiba.dev/lease";
pub(crate) const MANAGED_BY_LABEL: &str = "mochiba.dev/managed-by";
pub(crate) const MANAGED_BY_VALUE: &str = "gatehouse";
pub(crate) const ENGINE_LABEL: &str = "mochiba.dev/engine";

const WORKER_UID_GID: &str = "10001:10001";
const TMP_TMPFS_SPEC: &str = "/tmp:rw,noexec,nosuid,nodev,size=256m";
const MIN_STATE_TMPFS_MIB: u32 = 32;
const MAX_STATE_TMPFS_MIB: u32 = 4_096;

/// Strictly POSIX `/bin/sh` bootstrap script; receives token over a private FIFO and removes it before `exec`.
pub(crate) const BOOTSTRAP_SCRIPT: &str = "set -eu; umask 077; mkdir -p /var/lib/mochiba/workspaces /var/lib/mochiba/sessions /var/lib/mochiba/identity; chmod 700 /var/lib/mochiba /var/lib/mochiba/workspaces /var/lib/mochiba/sessions /var/lib/mochiba/identity; cp /seed/ca.pem /seed/worker.toml /var/lib/mochiba/; chmod 400 /var/lib/mochiba/ca.pem /var/lib/mochiba/worker.toml; mkfifo -m 600 /var/lib/mochiba/.token.fifo; cat /var/lib/mochiba/.token.fifo > /var/lib/mochiba/token; rm -f /var/lib/mochiba/.token.fifo; chmod 600 /var/lib/mochiba/token; gatehouse orchestrator enroll --endpoint \"$1\" --server-ca /var/lib/mochiba/ca.pem --bootstrap-token-file /var/lib/mochiba/token --machine-name \"$2\" --identity-dir /var/lib/mochiba/identity; rm -f /var/lib/mochiba/token; exec gatehouse orchestrator daemon --identity-dir /var/lib/mochiba/identity";

/// Strictly POSIX `/bin/sh` helper executed via `exec -i` to deliver the one-use token over stdin.
pub(crate) const TOKEN_DELIVERY_SCRIPT: &str = "set -eu; umask 077; i=0; while [ ! -p /var/lib/mochiba/.token.fifo ]; do i=$((i + 1)); [ \"$i\" -le 100 ] || exit 1; sleep 0.1 2>/dev/null || sleep 1; done; cat > /var/lib/mochiba/.token.fifo";

pub(crate) fn state_tmpfs_spec(memory_mib: u32) -> String {
    let size_mib = (memory_mib / 2).clamp(MIN_STATE_TMPFS_MIB, MAX_STATE_TMPFS_MIB);
    format!("/var/lib/mochiba:rw,nosuid,nodev,mode=0700,uid=10001,gid=10001,size={size_mib}m")
}

pub(crate) fn build_pull_args(
    engine: ContainerEngine,
    image: &str,
    auth_path_or_dir: &Path,
) -> Vec<OsString> {
    match engine {
        ContainerEngine::Podman => vec![
            OsString::from("pull"),
            OsString::from("--authfile"),
            auth_path_or_dir.as_os_str().to_os_string(),
            OsString::from(image),
        ],
        ContainerEngine::Docker => vec![
            OsString::from("--config"),
            auth_path_or_dir.as_os_str().to_os_string(),
            OsString::from("pull"),
            OsString::from(image),
        ],
    }
}

pub(crate) fn build_run_args(
    engine: ContainerEngine,
    config: &ContainerDeployConfig,
    id: Uuid,
    bootstrap: &Bootstrap,
    seed_dir: &Path,
) -> Vec<OsString> {
    let name = Bootstrap::machine_name(id);
    let mut args = vec![
        OsString::from("run"),
        OsString::from("-d"),
        OsString::from("--name"),
        OsString::from(&name),
        OsString::from("--restart=no"),
    ];
    if engine == ContainerEngine::Podman {
        args.push(OsString::from("--read-only-tmpfs=false"));
    }
    args.extend([
        OsString::from("--cap-drop=ALL"),
        OsString::from("--security-opt=no-new-privileges:true"),
        OsString::from("--read-only"),
        OsString::from("--tmpfs"),
        OsString::from(TMP_TMPFS_SPEC),
        OsString::from("--tmpfs"),
        OsString::from(state_tmpfs_spec(config.memory_mib)),
        OsString::from("--user"),
        OsString::from(WORKER_UID_GID),
        OsString::from("--cpus"),
        OsString::from(config.formatted_cpus()),
        OsString::from("--memory"),
        OsString::from(format!("{}m", config.memory_mib)),
        OsString::from("--pids-limit"),
        OsString::from(config.pids_limit.to_string()),
        OsString::from("--label"),
        OsString::from(format!("{MANAGED_BY_LABEL}={MANAGED_BY_VALUE}")),
        OsString::from("--label"),
        OsString::from(format!("{LEASE_LABEL}={id}")),
        OsString::from("--label"),
        OsString::from(format!("{ENGINE_LABEL}={}", engine.label_value())),
    ]);
    if let Some(network) = &config.network {
        args.push(OsString::from("--network"));
        args.push(OsString::from(network));
    }
    for host in &config.extra_hosts {
        args.push(OsString::from("--add-host"));
        args.push(OsString::from(host));
    }
    args.extend([
        OsString::from("--mount"),
        OsString::from(format!(
            "type=bind,src={},dst=/seed,readonly",
            seed_dir.display()
        )),
        OsString::from("-e"),
        OsString::from("GATEHOUSE_ORCH_CONFIG=/var/lib/mochiba/worker.toml"),
        OsString::from("-e"),
        OsString::from("HOME=/var/lib/mochiba"),
        OsString::from("--entrypoint"),
        OsString::from("/bin/sh"),
        OsString::from(&config.image),
        OsString::from("-c"),
        OsString::from(BOOTSTRAP_SCRIPT),
        OsString::from("worker"),
        OsString::from(&bootstrap.endpoint),
        OsString::from(name),
    ]);
    args
}

pub(crate) fn build_token_exec_args(container_id: &str) -> Vec<OsString> {
    vec![
        OsString::from("exec"),
        OsString::from("-i"),
        OsString::from("--user"),
        OsString::from(WORKER_UID_GID),
        OsString::from(container_id),
        OsString::from("/bin/sh"),
        OsString::from("-c"),
        OsString::from(TOKEN_DELIVERY_SCRIPT),
    ]
}

pub(crate) fn build_inspect_args(name: &str) -> Vec<OsString> {
    vec![
        OsString::from("inspect"),
        OsString::from("--type"),
        OsString::from("container"),
        OsString::from("--format"),
        OsString::from("{{.Id}}\t{{json .Config.Labels}}"),
        OsString::from(name),
    ]
}

pub(crate) fn build_remove_args(container_id: &str) -> Vec<OsString> {
    vec![
        OsString::from("rm"),
        OsString::from("-f"),
        OsString::from(container_id),
    ]
}

pub(crate) fn build_list_managed_args(engine: ContainerEngine) -> Vec<OsString> {
    let format_template = match engine {
        ContainerEngine::Docker => {
            "{{.Names}}\t{{.Label \"mochiba.dev/lease\"}}\t{{.Label \"mochiba.dev/managed-by\"}}\t{{.Label \"mochiba.dev/engine\"}}"
        }
        ContainerEngine::Podman => {
            "{{.Names}}\t{{index .Labels \"mochiba.dev/lease\"}}\t{{index .Labels \"mochiba.dev/managed-by\"}}\t{{index .Labels \"mochiba.dev/engine\"}}"
        }
    };
    vec![
        OsString::from("ps"),
        OsString::from("-a"),
        OsString::from("--filter"),
        OsString::from(format!("label={MANAGED_BY_LABEL}={MANAGED_BY_VALUE}")),
        OsString::from("--filter"),
        OsString::from(format!("label={LEASE_LABEL}")),
        OsString::from("--filter"),
        OsString::from(format!("label={ENGINE_LABEL}={}", engine.label_value())),
        OsString::from("--format"),
        OsString::from(format_template),
    ]
}
