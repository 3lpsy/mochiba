use serde::{Deserialize, Serialize};

/// Host packet filter engine selected by orchestrator configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallEngine {
    #[default]
    Nftables,
    Iptables,
}

/// Target workload attachment point for a per-session network isolation rule set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnforcementTarget {
    ContainerBridge {
        bridge_name: String,
    },
    TapInterface {
        tap_name: String,
    },
    KubernetesPod {
        namespace: String,
        pod_name: String,
        instance_label: String,
        policy_name: String,
    },
    LibvirtDomain {
        domain_name: String,
        filter_name: String,
    },
}

/// Opaque persisted handle returned when an isolation rule set is applied.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppliedRuleHandle {
    pub handle_id: String,
}

/// Startup probe status returned by a [`crate::NetworkEnforcer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnforcerStatus {
    pub is_verified: bool,
    pub backend: String,
    pub detail: String,
}
