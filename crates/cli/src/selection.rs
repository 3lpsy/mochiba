use clap::ValueEnum;
use serde::Deserialize;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum BackendSelection {
    Local,
    Docker,
    Podman,
    Firemage,
    Kubernetes,
    Libvirt,
    Firecracker,
    Bwrap,
}

impl From<BackendSelection> for gatehouse_wire::RuntimeBackend {
    fn from(value: BackendSelection) -> Self {
        match value {
            BackendSelection::Local => Self::Local,
            BackendSelection::Docker => Self::Docker,
            BackendSelection::Podman => Self::Podman,
            BackendSelection::Firemage => Self::Firemage,
            BackendSelection::Kubernetes => Self::Kubernetes,
            BackendSelection::Libvirt => Self::Libvirt,
            BackendSelection::Firecracker => Self::Firecracker,
            BackendSelection::Bwrap => Self::Bwrap,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum LibvirtImageSource {
    OciContainer,
    VmDisk,
}

impl FromStr for LibvirtImageSource {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().replace('-', "_").as_str() {
            "oci_container" => Ok(Self::OciContainer),
            "vm_disk" => Ok(Self::VmDisk),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum LibvirtSupervisorTransport {
    VirtioSerial,
    Vsock,
}

impl FromStr for LibvirtSupervisorTransport {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().replace('-', "_").as_str() {
            "virtio_serial" => Ok(Self::VirtioSerial),
            "vsock" => Ok(Self::Vsock),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum FirecrackerBootMode {
    OciImage,
    ByoDrive,
}

impl FromStr for FirecrackerBootMode {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().replace('-', "_").as_str() {
            "oci_image" | "oci" => Ok(Self::OciImage),
            "byo_drive" | "byo" => Ok(Self::ByoDrive),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum PlacementSelection {
    Host,
    SharedContainer,
    KubernetesPod,
    VirtualMachine,
}

impl From<PlacementSelection> for gatehouse_wire::RuntimePlacement {
    fn from(value: PlacementSelection) -> Self {
        match value {
            PlacementSelection::Host => Self::Host,
            PlacementSelection::SharedContainer => Self::SharedContainer,
            PlacementSelection::KubernetesPod => Self::KubernetesPod,
            PlacementSelection::VirtualMachine => Self::VirtualMachine,
        }
    }
}

impl FromStr for PlacementSelection {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().replace('-', "_").as_str() {
            "host" => Ok(Self::Host),
            "shared_container" => Ok(Self::SharedContainer),
            "kubernetes_pod" => Ok(Self::KubernetesPod),
            "virtual_machine" => Ok(Self::VirtualMachine),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum DockerNetwork {
    None,
    Bridge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum ContainerIdentityMapping {
    Host,
}

impl std::str::FromStr for ContainerIdentityMapping {
    type Err = ();
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        if value.eq_ignore_ascii_case("host") {
            Ok(Self::Host)
        } else {
            Err(())
        }
    }
}

impl FromStr for BackendSelection {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "firemage" => Ok(Self::Firemage),
            "firecracker" => Ok(Self::Firecracker),
            "local" => Ok(Self::Local),
            "docker" => Ok(Self::Docker),
            "podman" => Ok(Self::Podman),
            "kubernetes" => Ok(Self::Kubernetes),
            "libvirt" => Ok(Self::Libvirt),
            "bwrap" => Ok(Self::Bwrap),
            _ => Err(()),
        }
    }
}

impl FromStr for DockerNetwork {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "none" => Ok(Self::None),
            "bridge" => Ok(Self::Bridge),
            _ => Err(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum KubernetesDnsPolicy {
    ClusterFirst,
    Default,
    None,
}

impl KubernetesDnsPolicy {
    pub const fn as_k8s_str(self) -> &'static str {
        match self {
            Self::ClusterFirst => "ClusterFirst",
            Self::Default => "Default",
            Self::None => "None",
        }
    }
}

impl FromStr for KubernetesDnsPolicy {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().replace('-', "_").as_str() {
            "cluster_first" | "clusterfirst" => Ok(Self::ClusterFirst),
            "default" => Ok(Self::Default),
            "none" => Ok(Self::None),
            _ => Err(()),
        }
    }
}
