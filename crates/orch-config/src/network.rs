use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use gatehouse_wire::RuntimeCapability;
use serde::{Deserialize, Serialize};

use crate::env_parse::EnvReader;
use crate::partial_firecracker::normalize_absolute;
use crate::{BackendSelection, ConfigError, DockerNetwork, OrchestratorConfig};

/// Host packet filter engine for container bridge and Firecracker TAP isolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirewallEngine {
    #[default]
    Nftables,
    Iptables,
}

impl FromStr for FirewallEngine {
    type Err = &'static str;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "nftables" | "nft" => Ok(Self::Nftables),
            "iptables" | "ipt" => Ok(Self::Iptables),
            _ => Err("expected nftables or iptables"),
        }
    }
}

#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkRuntimeConfig {
    pub is_enabled: bool,
    pub is_tls_interception_enabled: bool,
    pub is_service_tunnels_enabled: bool,
    pub gatehouse_egress_tunnel: bool,
    pub egress_credential_injection: bool,
    pub git_ssh_proxy: bool,
    pub socks5_proxy: bool,
    pub bind_address: IpAddr,
    pub prompt_timeout: Duration,
    pub upstream_ca_files: Vec<PathBuf>,
    pub reserved_loopback_ports: BTreeSet<u16>,
    pub dns_servers: Vec<IpAddr>,
}

impl Default for NetworkRuntimeConfig {
    fn default() -> Self {
        Self {
            is_enabled: false,
            is_tls_interception_enabled: false,
            is_service_tunnels_enabled: false,
            gatehouse_egress_tunnel: false,
            egress_credential_injection: false,
            git_ssh_proxy: false,
            socks5_proxy: false,
            bind_address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            prompt_timeout: Duration::from_mins(1),
            upstream_ca_files: Vec::new(),
            reserved_loopback_ports: BTreeSet::new(),
            dns_servers: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct PartialNetworkConfig {
    pub enabled: Option<bool>,
    pub tls_interception: Option<bool>,
    pub service_tunnels: Option<bool>,
    pub gatehouse_egress_tunnel: Option<bool>,
    pub egress_credential_injection: Option<bool>,
    pub git_ssh_proxy: Option<bool>,
    pub socks5_proxy: Option<bool>,
    pub bind_address: Option<IpAddr>,
    pub prompt_timeout_seconds: Option<u32>,
    pub upstream_ca_files: Option<Vec<PathBuf>>,
    pub reserved_loopback_ports: Option<Vec<u16>>,
    pub dns_servers: Option<Vec<IpAddr>>,
}

impl PartialNetworkConfig {
    pub(crate) fn merge(&mut self, higher: Self) {
        if higher.enabled.is_some() {
            self.enabled = higher.enabled;
        }
        if higher.tls_interception.is_some() {
            self.tls_interception = higher.tls_interception;
        }
        if higher.service_tunnels.is_some() {
            self.service_tunnels = higher.service_tunnels;
        }
        if higher.gatehouse_egress_tunnel.is_some() {
            self.gatehouse_egress_tunnel = higher.gatehouse_egress_tunnel;
        }
        if higher.egress_credential_injection.is_some() {
            self.egress_credential_injection = higher.egress_credential_injection;
        }
        if higher.git_ssh_proxy.is_some() {
            self.git_ssh_proxy = higher.git_ssh_proxy;
        }
        if higher.socks5_proxy.is_some() {
            self.socks5_proxy = higher.socks5_proxy;
        }
        if higher.bind_address.is_some() {
            self.bind_address = higher.bind_address;
        }
        if higher.prompt_timeout_seconds.is_some() {
            self.prompt_timeout_seconds = higher.prompt_timeout_seconds;
        }
        if higher.upstream_ca_files.is_some() {
            self.upstream_ca_files = higher.upstream_ca_files;
        }
        if higher.reserved_loopback_ports.is_some() {
            self.reserved_loopback_ports = higher.reserved_loopback_ports;
        }
        if higher.dns_servers.is_some() {
            self.dns_servers = higher.dns_servers;
        }
    }

    pub(crate) fn absolutize_paths(&mut self, base: &Path) {
        if let Some(files) = &mut self.upstream_ca_files {
            for file in files {
                *file = normalize_absolute(base, file);
            }
        }
    }

    pub(crate) fn from_env(reader: &EnvReader<'_>) -> Result<Self, ConfigError> {
        Ok(Self {
            enabled: reader.parse("GATEHOUSE_ORCH_NETWORK_ENABLED")?,
            tls_interception: reader.parse("GATEHOUSE_ORCH_NETWORK_TLS_INTERCEPTION")?,
            service_tunnels: reader.parse("GATEHOUSE_ORCH_NETWORK_SERVICE_TUNNELS")?,
            gatehouse_egress_tunnel: reader
                .parse("GATEHOUSE_ORCH_NETWORK_GATEHOUSE_EGRESS_TUNNEL")?,
            egress_credential_injection: reader
                .parse("GATEHOUSE_ORCH_NETWORK_EGRESS_CREDENTIAL_INJECTION")?,
            git_ssh_proxy: reader.parse("GATEHOUSE_ORCH_NETWORK_GIT_SSH_PROXY")?,
            socks5_proxy: reader.parse("GATEHOUSE_ORCH_NETWORK_SOCKS5_PROXY")?,
            bind_address: reader.parse("GATEHOUSE_ORCH_NETWORK_BIND_ADDRESS")?,
            prompt_timeout_seconds: reader
                .parse("GATEHOUSE_ORCH_NETWORK_PROMPT_TIMEOUT_SECONDS")?,
            upstream_ca_files: reader.paths("GATEHOUSE_ORCH_NETWORK_UPSTREAM_CA_FILES")?,
            reserved_loopback_ports: reader
                .list("GATEHOUSE_ORCH_NETWORK_RESERVED_LOOPBACK_PORTS")?,
            dns_servers: reader.list("GATEHOUSE_ORCH_NETWORK_DNS_SERVERS")?,
        })
    }

    pub(crate) fn resolve(self) -> NetworkRuntimeConfig {
        let default = NetworkRuntimeConfig::default();
        NetworkRuntimeConfig {
            is_enabled: self.enabled.unwrap_or(default.is_enabled),
            is_tls_interception_enabled: self
                .tls_interception
                .unwrap_or(default.is_tls_interception_enabled),
            is_service_tunnels_enabled: self
                .service_tunnels
                .unwrap_or(default.is_service_tunnels_enabled),
            gatehouse_egress_tunnel: self
                .gatehouse_egress_tunnel
                .unwrap_or(default.gatehouse_egress_tunnel),
            egress_credential_injection: self
                .egress_credential_injection
                .unwrap_or(default.egress_credential_injection),
            git_ssh_proxy: self.git_ssh_proxy.unwrap_or(default.git_ssh_proxy),
            socks5_proxy: self.socks5_proxy.unwrap_or(default.socks5_proxy),
            bind_address: self.bind_address.unwrap_or(default.bind_address),
            prompt_timeout: self
                .prompt_timeout_seconds
                .map_or(default.prompt_timeout, |seconds| {
                    Duration::from_secs(u64::from(seconds))
                }),
            upstream_ca_files: self.upstream_ca_files.unwrap_or_default(),
            reserved_loopback_ports: self
                .reserved_loopback_ports
                .unwrap_or_default()
                .into_iter()
                .collect(),
            dns_servers: self.dns_servers.unwrap_or_default(),
        }
    }
}

pub(crate) fn ensure_network(config: &OrchestratorConfig) -> Result<(), ConfigError> {
    let net = &config.network;
    if net.bind_address.is_unspecified() || net.bind_address.is_multicast() {
        return Err(ConfigError::field(
            "network.bind_address",
            "must be a specific unicast IP address (not 0.0.0.0, ::, or multicast)",
        ));
    }
    if net.prompt_timeout < Duration::from_secs(5) || net.prompt_timeout > Duration::from_mins(5) {
        return Err(ConfigError::field(
            "network.prompt_timeout_seconds",
            "must be between 5 and 300 seconds",
        ));
    }
    if net.upstream_ca_files.len() > 16 || net.upstream_ca_files.iter().any(|f| !f.is_absolute()) {
        return Err(ConfigError::field(
            "network.upstream_ca_files",
            "allows at most 16 absolute upstream CA file paths",
        ));
    }
    if net.reserved_loopback_ports.len() > 64 || net.reserved_loopback_ports.contains(&0) {
        return Err(ConfigError::field(
            "network.reserved_loopback_ports",
            "allows at most 64 nonzero reserved loopback ports",
        ));
    }
    if net.is_service_tunnels_enabled && config.backend != BackendSelection::Local {
        return Err(ConfigError::field(
            "network.service_tunnels",
            "service tunnels are only supported on the local backend",
        ));
    }
    if net.dns_servers.len() > 4
        || net
            .dns_servers
            .iter()
            .any(|ip| ip.is_unspecified() || ip.is_multicast())
    {
        return Err(ConfigError::field(
            "network.dns_servers",
            "requires at most 4 specific unicast IP addresses",
        ));
    }
    if net.is_tls_interception_enabled && !net.is_enabled {
        return Err(ConfigError::field(
            "network.tls_interception",
            "requires network.enabled = true",
        ));
    }
    if !net.is_enabled && !net.gatehouse_egress_tunnel {
        return Ok(());
    }
    match config.backend {
        BackendSelection::Local => Ok(()),
        BackendSelection::Bwrap => {
            if !net.bind_address.is_loopback() {
                return Err(ConfigError::field(
                    "network.bind_address",
                    "bubblewrap policy proxy requires a loopback bind address (127.0.0.1 or ::1)",
                ));
            }
            Ok(())
        }
        BackendSelection::Firemage if net.gatehouse_egress_tunnel => Ok(()),
        BackendSelection::Docker | BackendSelection::Podman => {
            if config.container().network != DockerNetwork::Bridge {
                return Err(ConfigError::field(
                    "network.enabled",
                    "container policy proxy requires bridge container networking",
                ));
            }
            if net.bind_address.is_loopback() {
                return Err(ConfigError::field(
                    "network.bind_address",
                    "container policy proxy requires a non-loopback unicast IP reachable from bridge containers",
                ));
            }
            Ok(())
        }
        BackendSelection::Kubernetes
        | BackendSelection::Libvirt
        | BackendSelection::Firecracker => {
            if net.bind_address.is_loopback() {
                return Err(ConfigError::field(
                    "network.bind_address",
                    "non-local policy proxy requires a non-loopback unicast IP reachable from pods or VMs",
                ));
            }
            Ok(())
        }
        BackendSelection::Firemage => Err(ConfigError::field(
            "network.enabled",
            "network policy proxy is not supported on the firemage backend",
        )),
    }
}

pub(crate) fn advertised_network_capabilities(
    config: &OrchestratorConfig,
) -> BTreeSet<RuntimeCapability> {
    let mut caps = BTreeSet::new();
    if ensure_network(config).is_err() {
        return caps;
    }
    let net = &config.network;
    let is_egress_active = net.is_enabled || net.gatehouse_egress_tunnel;
    if net.is_enabled {
        caps.insert(RuntimeCapability::HttpPolicy);
        caps.insert(RuntimeCapability::DnsPolicy);
        caps.insert(RuntimeCapability::EgressTelemetry);
        if net.is_tls_interception_enabled {
            caps.insert(RuntimeCapability::TlsInterception);
        }
        if net.egress_credential_injection {
            caps.insert(RuntimeCapability::EgressCredentialInjection);
        }
    }
    if net.gatehouse_egress_tunnel {
        caps.insert(RuntimeCapability::GatehouseEgressTunnel);
        caps.insert(RuntimeCapability::HttpPolicy);
        caps.insert(RuntimeCapability::DnsPolicy);
        caps.insert(RuntimeCapability::EgressTelemetry);
        caps.insert(RuntimeCapability::EgressCredentialInjection);
    }
    if is_egress_active && net.socks5_proxy {
        caps.insert(RuntimeCapability::Socks5Proxy);
    }
    // Filtered SSH agent socket is reachable only on host-local and bind-mounted container runtimes.
    if is_egress_active
        && net.git_ssh_proxy
        && matches!(
            config.backend,
            BackendSelection::Local
                | BackendSelection::Docker
                | BackendSelection::Podman
                | BackendSelection::Bwrap
        )
    {
        caps.insert(RuntimeCapability::GitSshProxy);
    }
    if net.is_service_tunnels_enabled {
        caps.insert(RuntimeCapability::ServiceTunnels);
    }
    caps
}
