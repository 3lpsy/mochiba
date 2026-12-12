use gatehouse_wire::{ProfileId, RuntimeBackend, RuntimePlacement};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkerBackend {
    Kubernetes,
    Libvirt,
    Firemage,
    Firecracker,
    Docker,
    Podman,
    Ssh,
    External,
    AwsEc2,
    Boat,
}

impl WorkerBackend {
    /// Returns the canonical wire string identifier for this provisioner backend.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Kubernetes => "kubernetes",
            Self::Libvirt => "libvirt",
            Self::Firemage => "firemage",
            Self::Firecracker => "firecracker",
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Ssh => "ssh",
            Self::External => "external",
            Self::AwsEc2 => "aws_ec2",
            Self::Boat => "boat",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct WorkerTemplate {
    pub id: String,
    pub profile_id: ProfileId,
    pub backend: WorkerBackend,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_provider: Option<String>,
    pub capacity: u16,
    pub lifetime_seconds: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_backend: Option<RuntimeBackend>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<RuntimePlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}
