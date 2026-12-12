use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;

use crate::{EnvironmentVariables, RuntimeError};

/// Maximum published container/guest ports allowed per launched process.
pub const MAX_PUBLISHED_PORTS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuntimeIdentity {
    Current,
    Unix {
        uid: u32,
        gid: u32,
        supplementary_groups: Vec<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkPolicy {
    None,
    Loopback,
    Outbound,
    Policy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetworkIsolationSpec {
    pub session_key: String,
    pub proxy_address: SocketAddr,
    pub dns_servers: Vec<IpAddr>,
    pub is_cluster_dns_allowed: bool,
    pub extra_allowed_tcp: Vec<SocketAddr>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedWorkspaceInput {
    /// Standalone materialized host checkout for container or VM staging.
    Directory { host_path: PathBuf },
    /// Verified Git bundle staged into an isolated runtime (e.g. Kubernetes init container).
    Bundle {
        path: PathBuf,
        sha256: String,
        commit: String,
        canonical_url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    pub source: PathBuf,
    pub target: PathBuf,
    pub is_read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublishedPort {
    pub name: String,
    pub container_port: u16,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResourceLimits {
    pub memory_bytes: Option<u64>,
    pub cpu_cores: Option<f64>,
    pub pids: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LaunchSpec {
    pub auth_files: Vec<crate::HarnessAuthFile>,
    pub mcp_ca_pem: Option<String>,
    pub proxy_ca_pem: Option<String>,
    pub network_isolation: Option<NetworkIsolationSpec>,
    pub staged_workspace: Option<StagedWorkspaceInput>,
    pub required_capabilities: BTreeSet<gatehouse_wire::RuntimeCapability>,
    pub executable: String,
    pub arguments: Vec<String>,
    pub environment: EnvironmentVariables,
    pub working_directory: PathBuf,
    pub home_directory: PathBuf,
    pub identity: RuntimeIdentity,
    pub network: NetworkPolicy,
    pub mounts: Vec<Mount>,
    pub published_ports: Vec<PublishedPort>,
    pub resource_limits: ResourceLimits,
    pub container_image: Option<String>,
}

impl LaunchSpec {
    pub fn new(
        executable: impl Into<String>,
        working_directory: impl Into<PathBuf>,
        home_directory: impl Into<PathBuf>,
    ) -> Self {
        Self {
            auth_files: Vec::new(),
            mcp_ca_pem: None,
            proxy_ca_pem: None,
            network_isolation: None,
            staged_workspace: None,
            required_capabilities: BTreeSet::new(),
            executable: executable.into(),
            arguments: Vec::new(),
            environment: EnvironmentVariables::default(),
            working_directory: working_directory.into(),
            home_directory: home_directory.into(),
            identity: RuntimeIdentity::Current,
            network: NetworkPolicy::Outbound,
            mounts: Vec::new(),
            published_ports: Vec::new(),
            resource_limits: ResourceLimits::default(),
            container_image: None,
        }
    }

    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        super::validation::ensure_launch_spec(self)
    }
}

impl NetworkIsolationSpec {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        super::validation::ensure_network_isolation(self)
    }
}

impl StagedWorkspaceInput {
    pub fn ensure_valid(&self) -> Result<(), RuntimeError> {
        super::validation::ensure_staged_workspace(self)
    }
}
