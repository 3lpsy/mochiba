use crate::{FiremageConfig, config::RootfsMode, network::GuestRoute};
use deployer::{Bootstrap, DeployError};
use serde_json::{Value, json};
use uuid::Uuid;

const WORKER_BASE: &str = "/var/lib/mochiba-worker";

pub(crate) fn definition(
    cfg: &FiremageConfig,
    id: Uuid,
    route: &GuestRoute,
    bootstrap: &Bootstrap,
) -> Result<Value, DeployError> {
    bootstrap.ensure_zero_secret()?;
    let name = Bootstrap::machine_name(id);
    let secrets = [("token", "token"), ("config", "worker.toml")].map(|(suffix, file)| {
        json!({
            "secret": format!("{name}-{suffix}"),
            "destination": format!("{WORKER_BASE}/{file}"),
            "uid": 10001,
            "gid": 10001,
            "mode": 256
        })
    });

    let mut spec = json!({
        "name": name,
        "kind": "job",
        "keep_latest": 1,
        "vcpus": cfg.vcpus,
        "memory_mib": cfg.memory_mib,
        "security": {"mode": "jailed"},
        "kernel": {"kind": "kernel", "name": cfg.kernel},
        "network": {"network": cfg.network_id},
        "egress_policies": [cfg.egress_policy_id],
        "files": [{
            "path": "ca.pem",
            "content": bootstrap.server_ca,
            "destination": format!("{WORKER_BASE}/ca.pem"),
            "uid": 10001,
            "gid": 10001,
            "mode": 256
        }],
        "secret_attachments": secrets,
        "environment": {
            "MOCHIBA_COMPUTE_ID": id,
            "HOME": WORKER_BASE,
            "GATEHOUSE_ORCH_CONFIG": format!("{WORKER_BASE}/worker.toml")
        }
    });

    let spec_obj = spec.as_object_mut().ok_or(DeployError::Invalid)?;
    match cfg.rootfs_mode()? {
        RootfsMode::Oci { image, disk_mib } => {
            spec_obj.insert(
                "rootfs".into(),
                json!({
                    "kind": "oci",
                    "image": image,
                    "size_mib": disk_mib,
                    "connection": proxy_connection(cfg.upstream_proxy_id)
                }),
            );
            spec_obj.insert("userdata".into(), json!(oci_setup_script(route)));
            spec_obj.insert("workload".into(), oci_workload(route, &name));
        }
        RootfsMode::Remote(remote) => {
            // Firemage forbids workload on non-OCI rootfs, so userdata runs enroll and daemon.
            spec_obj.insert(
                "rootfs".into(),
                json!({
                    "kind": "remote",
                    "url": remote.url.as_str(),
                    "sha256": remote.sha256.to_ascii_lowercase(),
                    "connection": proxy_connection(cfg.upstream_proxy_id)
                }),
            );
            spec_obj.insert(
                "userdata".into(),
                json!(custom_rootfs_userdata(route, &name)),
            );
        }
        RootfsMode::Local(path) => {
            let path = path.to_str().ok_or(DeployError::Invalid)?;
            spec_obj.insert("rootfs".into(), json!({"kind": "local", "path": path}));
            spec_obj.insert(
                "userdata".into(),
                json!(custom_rootfs_userdata(route, &name)),
            );
        }
    }

    // Omit boot_args when unset because Firemage expects a String, never null.
    if let Some(boot_args) = &cfg.boot_args {
        spec_obj.insert("boot_args".into(), json!(boot_args));
    }

    Ok(spec)
}

fn proxy_connection(proxy_id: Uuid) -> Value {
    json!({"route": {"mode": "proxy", "proxy": proxy_id}, "dns": "server"})
}

fn oci_setup_script(route: &GuestRoute) -> String {
    // The TLS authority stays the gateway's DNS name while the guest connects to Firemage's tunnel.
    format!(
        "set -eu\numask 077\nif command -v ip >/dev/null 2>&1; then ip link set lo up || true; fi\nprintf '%s %s\\n' '{}' '{}' >> /etc/hosts\nmkdir -p {WORKER_BASE}/workspaces {WORKER_BASE}/sessions\nchown 10001:10001 {WORKER_BASE} {WORKER_BASE}/workspaces {WORKER_BASE}/sessions\nchmod 0700 {WORKER_BASE} {WORKER_BASE}/sessions\n",
        route.address,
        route.endpoint.host_str().unwrap_or_default()
    )
}

fn oci_workload(route: &GuestRoute, name: &str) -> Value {
    let run = r#"set -eu
umask 077
gatehouse orchestrator enroll --endpoint "$1" --server-ca "$HOME/ca.pem" --bootstrap-token-file "$HOME/token" --machine-name "$2" --identity-dir "$HOME/identity"
rm -f "$HOME/token"
exec gatehouse orchestrator daemon --identity-dir "$HOME/identity""#;
    json!({
        "command": [
            "setpriv",
            "--reuid=10001",
            "--regid=10001",
            "--clear-groups",
            "--no-new-privs",
            "/bin/sh",
            "-c",
            run,
            "worker",
            route.endpoint.origin().ascii_serialization(),
            name
        ]
    })
}

fn custom_rootfs_userdata(route: &GuestRoute, name: &str) -> String {
    let endpoint = route.endpoint.origin().ascii_serialization();
    format!(
        "#!/bin/sh\nset -eu\numask 077\nif command -v ip >/dev/null 2>&1; then ip link set lo up || true; fi\nprintf '%s %s\\n' '{}' '{}' >> /etc/hosts\nmkdir -p {WORKER_BASE}/workspaces {WORKER_BASE}/identity {WORKER_BASE}/sessions\nchown 10001:10001 {WORKER_BASE} {WORKER_BASE}/workspaces {WORKER_BASE}/identity {WORKER_BASE}/sessions\nchmod 0700 {WORKER_BASE} {WORKER_BASE}/workspaces {WORKER_BASE}/identity {WORKER_BASE}/sessions\nexport HOME={WORKER_BASE}\nexport GATEHOUSE_ORCH_CONFIG={WORKER_BASE}/worker.toml\nexec setpriv --reuid=10001 --regid=10001 --clear-groups --no-new-privs /bin/sh -c 'set -eu; umask 077; gatehouse orchestrator enroll --endpoint \"$1\" --server-ca \"$HOME/ca.pem\" --bootstrap-token-file \"$HOME/token\" --machine-name \"$2\" --identity-dir \"$HOME/identity\"; rm -f \"$HOME/token\"; exec gatehouse orchestrator daemon --identity-dir \"$HOME/identity\"' worker '{endpoint}' '{name}'\n",
        route.address,
        route.endpoint.host_str().unwrap_or_default(),
    )
}
