use std::sync::Arc;

use deployer::Backend;
use gatehouse_wire::RuntimePlacement;
use mochiba_state::ServerError;
use serde::Deserialize;
use serde_json::Value;
use wire_workers::WorkerBackend;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Adapter {
    Kubernetes(deployer_kubernetes::KubernetesConfig),
    Libvirt(deployer_libvirt::LibvirtConfig),
    Firemage(deployer_firemage::FiremageConfig),
    Firecracker(deployer_firecracker::FirecrackerConfig),
    Docker(deployer_container::ContainerDeployConfig),
    Podman(deployer_container::ContainerDeployConfig),
    Ssh(deployer_ssh::SshDeployConfig),
    External(deployer_external::ExternalDeployConfig),
    AwsEc2(deployer_aws::AwsEc2DeployConfig),
    Boat(deployer_boat::BoatDeployConfig),
}

pub(super) struct LoadedAdapter {
    pub(super) kind: WorkerBackend,
    pub(super) display_provider: Option<String>,
    pub(super) driver: Arc<dyn Backend>,
}

impl LoadedAdapter {
    fn plain<B: Backend + 'static>(kind: WorkerBackend, driver: B) -> Self {
        Self {
            kind,
            display_provider: None,
            driver: Arc::new(driver),
        }
    }
}

/// Validates a template's backend configuration and constructs its provisioner driver.
pub(super) fn build_adapter(
    raw: Value,
    lifetime_seconds: u64,
) -> Result<LoadedAdapter, ServerError> {
    let adapter: Adapter = serde_json::from_value(raw).map_err(|_| ServerError::Invalid)?;
    match adapter {
        Adapter::Kubernetes(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::Kubernetes, value))
        }
        Adapter::Firemage(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::Firemage, value))
        }
        Adapter::Libvirt(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::Libvirt, value))
        }
        Adapter::Firecracker(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::Firecracker, value))
        }
        Adapter::Docker(value) => build_container(
            WorkerBackend::Docker,
            deployer_container::ContainerEngine::Docker,
            value,
        ),
        Adapter::Podman(value) => build_container(
            WorkerBackend::Podman,
            deployer_container::ContainerEngine::Podman,
            value,
        ),
        Adapter::Ssh(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::Ssh, value))
        }
        Adapter::External(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            let display_provider = value.normalized_display_provider();
            Ok(LoadedAdapter {
                kind: WorkerBackend::External,
                display_provider,
                driver: Arc::new(value),
            })
        }
        Adapter::AwsEc2(value) => {
            value.validate().map_err(|_| ServerError::Invalid)?;
            if lifetime_seconds > value.effective_max_lifetime_seconds() {
                return Err(ServerError::Invalid);
            }
            let deployer =
                deployer_aws::AwsEc2Deployer::new(value).map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::AwsEc2, deployer))
        }
        Adapter::Boat(mut value) => {
            if let Some(ttl) = value.ttl_seconds {
                if ttl > lifetime_seconds {
                    return Err(ServerError::Invalid);
                }
            } else {
                value.ttl_seconds = Some(lifetime_seconds);
            }
            value.validate().map_err(|_| ServerError::Invalid)?;
            Ok(LoadedAdapter::plain(WorkerBackend::Boat, value))
        }
    }
}

fn build_container(
    kind: WorkerBackend,
    engine: deployer_container::ContainerEngine,
    config: deployer_container::ContainerDeployConfig,
) -> Result<LoadedAdapter, ServerError> {
    let deployer = deployer_container::ContainerDeployer::new(engine, config)
        .map_err(|_| ServerError::Invalid)?;
    Ok(LoadedAdapter::plain(kind, deployer))
}

/// Returns the default runtime placement advertised when `worker.toml` omits `placement`.
pub(super) const fn default_placement(backend: WorkerBackend) -> Option<RuntimePlacement> {
    match backend {
        WorkerBackend::Kubernetes => Some(RuntimePlacement::KubernetesPod),
        WorkerBackend::Docker | WorkerBackend::Podman => Some(RuntimePlacement::SharedContainer),
        WorkerBackend::Libvirt
        | WorkerBackend::Firemage
        | WorkerBackend::Firecracker
        | WorkerBackend::AwsEc2
        | WorkerBackend::Boat => Some(RuntimePlacement::VirtualMachine),
        WorkerBackend::Ssh => Some(RuntimePlacement::Host),
        WorkerBackend::External => None,
    }
}
