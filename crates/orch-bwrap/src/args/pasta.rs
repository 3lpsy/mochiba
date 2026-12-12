use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::path::Path;

use orch_runtime::RuntimeError;

/// Host-to-sandbox loopback TCP forward specification for `pasta -t`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PublishedPortForward {
    pub name: String,
    pub host_port: u16,
    pub container_port: u16,
}

/// Build deterministic `pasta --splice-only` arguments attaching to `bwrap_child_pid`.
/// `-T` accepts port lists only (never an `<ip>/` prefix); `-4`/`-6` restricts address family when homogeneous.
pub(crate) fn build_pasta_args(
    bwrap_child_pid: u32,
    egress_endpoints: &[SocketAddr],
    published_ports: &[PublishedPortForward],
    pid_file: &Path,
) -> Result<Vec<String>, RuntimeError> {
    if bwrap_child_pid <= 1 {
        return Err(RuntimeError::invalid(
            "pasta.child_pid",
            "must be greater than 1",
        ));
    }
    if egress_endpoints.is_empty() {
        return Err(RuntimeError::invalid(
            "pasta.egress_endpoints",
            "at least one loopback egress endpoint is required",
        ));
    }
    let pid_file_str = pid_file
        .to_str()
        .ok_or_else(|| RuntimeError::invalid("pasta.pid_file", "must be valid UTF-8"))?;

    let mut ports = BTreeSet::new();
    let mut has_v4 = !published_ports.is_empty();
    let mut has_v6 = false;
    for addr in egress_endpoints {
        if !addr.ip().is_loopback() {
            return Err(RuntimeError::invalid(
                "network_isolation",
                "bubblewrap pasta mode requires loopback proxy endpoints",
            ));
        }
        if addr.is_ipv4() {
            has_v4 = true;
        } else {
            has_v6 = true;
        }
        ports.insert(addr.port());
    }

    let mut args = vec![
        "--foreground".to_owned(),
        "--quiet".to_owned(),
        "--splice-only".to_owned(),
        "--no-map-gw".to_owned(),
        "--no-dhcp".to_owned(),
        "--no-dhcpv6".to_owned(),
        "--no-ndp".to_owned(),
        "--no-ra".to_owned(),
        "--pid".to_owned(),
        pid_file_str.to_owned(),
    ];
    if has_v4 && !has_v6 {
        args.push("-4".to_owned());
    } else if has_v6 && !has_v4 {
        args.push("-6".to_owned());
    }
    args.extend([
        "-u".to_owned(),
        "none".to_owned(),
        "-U".to_owned(),
        "none".to_owned(),
    ]);

    if published_ports.is_empty() {
        args.push("-t".to_owned());
        args.push("none".to_owned());
    } else {
        let mappings: Vec<String> = published_ports
            .iter()
            .map(|p| format!("{}:{}", p.host_port, p.container_port))
            .collect();
        args.push("-t".to_owned());
        args.push(format!("127.0.0.1/{}", mappings.join(",")));
    }

    let port_list: Vec<String> = ports.into_iter().map(|p| p.to_string()).collect();
    args.push("-T".to_owned());
    args.push(port_list.join(","));

    args.push(bwrap_child_pid.to_string());
    Ok(args)
}
