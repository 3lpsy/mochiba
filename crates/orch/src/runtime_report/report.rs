use std::collections::BTreeSet;
use std::path::Path;

use gatehouse_wire::{
    EnforcementScope, ExecutionMechanism, HarnessIdentityMode, RuntimeBackend, RuntimeCapability,
    RuntimePlacement, RuntimeReport,
};
use orch_config::{BackendSelection, OrchestratorConfig};

use super::limitations::collect_limitations;

/// Assemble the structured runtime report advertised by an orchestrator.
pub fn build_runtime_report(
    config: &OrchestratorConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
) -> RuntimeReport {
    let placement = resolve_placement(config);
    build_runtime_report_with_placement(config, capabilities, placement)
}

fn build_runtime_report_with_placement(
    config: &OrchestratorConfig,
    capabilities: &BTreeSet<RuntimeCapability>,
    placement: RuntimePlacement,
) -> RuntimeReport {
    let backend = match config.backend {
        BackendSelection::Local => RuntimeBackend::Local,
        BackendSelection::Docker => RuntimeBackend::Docker,
        BackendSelection::Podman => RuntimeBackend::Podman,
        BackendSelection::Firemage => RuntimeBackend::Firemage,
        BackendSelection::Kubernetes => RuntimeBackend::Kubernetes,
        BackendSelection::Libvirt => RuntimeBackend::Libvirt,
        BackendSelection::Firecracker => RuntimeBackend::Firecracker,
        BackendSelection::Bwrap => RuntimeBackend::Bwrap,
    };
    let mechanism = ExecutionMechanism::from(backend);
    let identity_mode = match config.backend {
        BackendSelection::Local => {
            if config.local.is_current_identity_allowed {
                HarnessIdentityMode::CurrentUser
            } else {
                HarnessIdentityMode::AllowlistedUser
            }
        }
        BackendSelection::Bwrap => HarnessIdentityMode::CurrentUser,
        BackendSelection::Docker | BackendSelection::Podman | BackendSelection::Kubernetes => {
            HarnessIdentityMode::ContainerUser
        }
        BackendSelection::Firemage | BackendSelection::Libvirt | BackendSelection::Firecracker => {
            HarnessIdentityMode::GuestUser
        }
    };
    let enforcement_scope = match (mechanism, identity_mode) {
        (ExecutionMechanism::LocalProcess, HarnessIdentityMode::CurrentUser) => {
            EnforcementScope::None
        }
        (ExecutionMechanism::LocalProcess, _) => EnforcementScope::Process,
        (
            ExecutionMechanism::DockerContainer
            | ExecutionMechanism::PodmanContainer
            | ExecutionMechanism::KubernetesPod
            | ExecutionMechanism::BwrapSandbox,
            _,
        ) => EnforcementScope::Container,
        (
            ExecutionMechanism::FiremageVm
            | ExecutionMechanism::LibvirtVm
            | ExecutionMechanism::FirecrackerVm,
            _,
        ) => EnforcementScope::VirtualMachine,
    };

    let limitations = collect_limitations(config, capabilities, placement, mechanism);

    RuntimeReport {
        placement: Some(placement),
        mechanism: Some(mechanism),
        identity_mode: Some(identity_mode),
        enforcement_scope: Some(enforcement_scope),
        limitations,
    }
}

fn resolve_placement(config: &OrchestratorConfig) -> RuntimePlacement {
    if let Some(placement) = config.placement {
        return placement.into();
    }
    if config.backend == BackendSelection::Firemage {
        return RuntimePlacement::VirtualMachine;
    }
    if std::env::var_os("KUBERNETES_SERVICE_HOST").is_some_and(|value| !value.is_empty()) {
        return RuntimePlacement::KubernetesPod;
    }
    if Path::new("/.dockerenv").exists() || Path::new("/run/.containerenv").exists() {
        return RuntimePlacement::SharedContainer;
    }
    RuntimePlacement::Host
}
