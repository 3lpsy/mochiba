use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const MAX_RUNTIME_LIMITATIONS: usize = 16;
pub const MAX_RUNTIME_LIMITATION_BYTES: usize = 256;

/// Where the orchestrator itself is deployed, separate from how it launches harnesses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimePlacement {
    Host,
    SharedContainer,
    KubernetesPod,
    VirtualMachine,
}

/// How the orchestrator starts and supervises each harness process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMechanism {
    LocalProcess,
    DockerContainer,
    PodmanContainer,
    FiremageVm,
    KubernetesPod,
    LibvirtVm,
    FirecrackerVm,
    BwrapSandbox,
}

impl From<RuntimeBackend> for ExecutionMechanism {
    fn from(backend: RuntimeBackend) -> Self {
        match backend {
            RuntimeBackend::Local => Self::LocalProcess,
            RuntimeBackend::Docker => Self::DockerContainer,
            RuntimeBackend::Podman => Self::PodmanContainer,
            RuntimeBackend::Firemage => Self::FiremageVm,
            RuntimeBackend::Kubernetes => Self::KubernetesPod,
            RuntimeBackend::Libvirt => Self::LibvirtVm,
            RuntimeBackend::Firecracker => Self::FirecrackerVm,
            RuntimeBackend::Bwrap => Self::BwrapSandbox,
        }
    }
}

/// Which OS user identity the orchestrator permits for launched harness processes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarnessIdentityMode {
    CurrentUser,
    AllowlistedUser,
    ContainerUser,
    GuestUser,
}

/// Boundary at which runtime controls are enforced, distinct from deployment placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnforcementScope {
    None,
    Process,
    Container,
    VirtualMachine,
}

/// Structured runtime metadata reported by an orchestrator, independent of profile settings.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeReport {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<RuntimePlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mechanism: Option<ExecutionMechanism>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_mode: Option<HarnessIdentityMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enforcement_scope: Option<EnforcementScope>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub limitations: Vec<String>,
}

/// The execution backend configured by an orchestrator, independent of its deployment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeBackend {
    Local,
    Docker,
    Podman,
    Firemage,
    Kubernetes,
    Libvirt,
    Firecracker,
    Bwrap,
}

impl RuntimeBackend {
    pub fn is_guest_or_local_process(self) -> bool {
        matches!(self, Self::Local | Self::Firemage)
    }
}

/// Capabilities refer to the individual session, never aggregate host limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeCapability {
    ProcessExecution,
    IndependentTermination,
    Pty,
    FilesystemIsolation,
    SecretIsolation,
    NetworkIsolation,
    DnsPolicy,
    HttpPolicy,
    TlsInterception,
    ServiceTunnels,
    ResourceLimits,
    DurableReattachment,
    EgressCredentialInjection,
    GatehouseEgressTunnel,
    GitSshProxy,
    Socks5Proxy,
    EgressTelemetry,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum NetworkAccess {
    #[default]
    Unrestricted,
    Disabled,
    Loopback,
    /// Enforcement must resolve exactly this authorized policy revision.
    Policy {
        id: String,
        revision: u64,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeConstraints {
    #[serde(default)]
    pub required: BTreeSet<RuntimeCapability>,
    #[serde(default)]
    pub network: NetworkAccess,
}

impl std::str::FromStr for RuntimeCapability {
    type Err = &'static str;
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        serde_json::from_value(serde_json::Value::String(value.replace('-', "_")))
            .map_err(|_| "unknown runtime capability")
    }
}
