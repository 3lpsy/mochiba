use std::net::IpAddr;

use orch_runtime::NetworkIsolationSpec;
use serde_json::{Value, json};

use super::resources::{
    INSTANCE_LABEL, MANAGED_BY_LABEL, MANAGED_BY_VALUE, POD_LABEL, RUNTIME_LABEL, RUNTIME_VALUE,
};

/// Build a per-session `networking.k8s.io/v1` `NetworkPolicy` (zero egress when `isolation` is `None`).
pub(crate) fn build_network_policy(
    namespace: &str,
    policy_name: &str,
    pod_name: &str,
    instance_id: &str,
    isolation: Option<&NetworkIsolationSpec>,
) -> Value {
    let mut egress = Vec::new();
    if let Some(iso) = isolation {
        egress.push(tcp_egress_rule(
            iso.proxy_address.ip(),
            iso.proxy_address.port(),
        ));
        for addr in &iso.extra_allowed_tcp {
            egress.push(tcp_egress_rule(addr.ip(), addr.port()));
        }
        if iso.is_cluster_dns_allowed {
            egress.push(json!({
                "to": [{
                    "namespaceSelector": {
                        "matchLabels": { "kubernetes.io/metadata.name": "kube-system" }
                    },
                    "podSelector": {
                        "matchLabels": { "k8s-app": "kube-dns" }
                    }
                }],
                "ports": [
                    { "protocol": "UDP", "port": 53 },
                    { "protocol": "TCP", "port": 53 }
                ]
            }));
        }
        for dns in &iso.dns_servers {
            egress.push(json!({
                "to": [{ "ipBlock": { "cidr": host_cidr(*dns) } }],
                "ports": [
                    { "protocol": "UDP", "port": 53 },
                    { "protocol": "TCP", "port": 53 }
                ]
            }));
        }
    }
    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "NetworkPolicy",
        "metadata": {
            "name": policy_name,
            "namespace": namespace,
            "labels": {
                MANAGED_BY_LABEL: MANAGED_BY_VALUE,
                RUNTIME_LABEL: RUNTIME_VALUE,
                INSTANCE_LABEL: instance_id,
                POD_LABEL: pod_name,
            },
        },
        "spec": {
            "podSelector": {
                "matchLabels": {
                    INSTANCE_LABEL: instance_id,
                }
            },
            "policyTypes": ["Ingress", "Egress"],
            "ingress": [],
            "egress": egress,
        }
    })
}

/// Minimal `NetworkPolicy` used solely for `?dryRun=All` RBAC verification at startup.
pub(crate) fn build_probe_network_policy(namespace: &str) -> Value {
    build_network_policy(
        namespace,
        "gatehouse-np-probe",
        "gatehouse-probe",
        "probe",
        None,
    )
}

fn tcp_egress_rule(ip: IpAddr, port: u16) -> Value {
    json!({
        "to": [{ "ipBlock": { "cidr": host_cidr(ip) } }],
        "ports": [{ "protocol": "TCP", "port": port }]
    })
}

fn host_cidr(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(v4) => format!("{v4}/32"),
        IpAddr::V6(v6) => format!("{v6}/128"),
    }
}
