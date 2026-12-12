//! Layered orchestrator configuration: defaults < TOML < env < CLI.

mod acp;
mod bwrap;
mod env_parse;
mod environment;
mod error;
mod file;
mod firecracker;
mod kubernetes;
mod libvirt;
mod model;
mod network;
mod partial;
mod partial_bwrap;
mod partial_firecracker;
mod resolved;
mod validation;
mod validation_bwrap;
mod validation_firecracker;

pub use acp::{AcpAgentConfig, AcpConfig};
pub use bwrap::{BwrapRuntimeConfig, DEFAULT_BWRAP_RO_BIND_PATHS};
pub use environment::{Environment, MapEnvironment, SystemEnvironment};
pub use error::ConfigError;
pub use firecracker::{
    FirecrackerBootMode, FirecrackerBootSource, FirecrackerRuntimeConfig,
    FirecrackerTapNetworkConfig, FirecrackerVsockConfig,
};
pub use gatehouse_cli::{ConfigArgs, KubernetesDnsPolicy};
pub use kubernetes::KubernetesRuntimeConfig;
pub use model::{
    BackendSelection, ClaudeHarnessConfig, ContainerIdentityMapping, DockerConfig, DockerNetwork,
    HarnessConfig, HarnessConfigs, LibvirtImageSource, LibvirtRuntimeConfig,
    LibvirtSupervisorTransport, LocalConfig, OpenCodeHarnessConfig, OrchestratorConfig,
    PlacementSelection,
};
pub use network::{FirewallEngine, NetworkRuntimeConfig};

#[cfg(test)]
mod tests;
