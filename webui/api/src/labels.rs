//! Human-readable labels for two-layer orchestrator provisioning and session runtimes.

use std::borrow::Cow;

use gatehouse_wire::{
    EnforcementScope, ExecutionMechanism, HarnessIdentityMode, RuntimeBackend, RuntimePlacement,
};
use wire_workers::{WorkerBackend, WorkerTemplate};

/// Display name for the provisioning backend that creates an on-demand orchestrator.
pub fn worker_backend_label(backend: WorkerBackend) -> &'static str {
    match backend {
        WorkerBackend::Kubernetes => "Kubernetes",
        WorkerBackend::Libvirt => "libvirt",
        WorkerBackend::Firecracker => "Firecracker",
        WorkerBackend::Firemage => "Firemage",
        WorkerBackend::Docker => "Docker",
        WorkerBackend::Podman => "Podman",
        WorkerBackend::Ssh => "SSH",
        WorkerBackend::External => "External",
        WorkerBackend::AwsEc2 => "AWS EC2",
        WorkerBackend::Boat => "boat.dev",
    }
}

/// Display name for a template's provisioner, including `display_provider` for external bridges.
pub fn worker_provisioner_label(template: &WorkerTemplate) -> Cow<'static, str> {
    if template.backend == WorkerBackend::External
        && let Some(provider) = template
            .display_provider
            .as_deref()
            .map(str::trim)
            .filter(|label| !label.is_empty())
    {
        return Cow::Owned(format!("External ({provider})"));
    }
    Cow::Borrowed(worker_backend_label(template.backend))
}

/// Display name for the session runtime backend an orchestrator uses to launch harnesses.
pub fn runtime_backend_label(backend: RuntimeBackend) -> &'static str {
    match backend {
        RuntimeBackend::Local => "Local",
        RuntimeBackend::Docker => "Docker",
        RuntimeBackend::Podman => "Podman",
        RuntimeBackend::Kubernetes => "Kubernetes",
        RuntimeBackend::Libvirt => "libvirt",
        RuntimeBackend::Firecracker => "Firecracker",
        RuntimeBackend::Firemage => "Firemage",
        RuntimeBackend::Bwrap => "Bubblewrap",
    }
}

/// Display name for where an orchestrator itself runs.
pub fn runtime_placement_label(placement: RuntimePlacement) -> &'static str {
    match placement {
        RuntimePlacement::Host => "Host",
        RuntimePlacement::SharedContainer => "Shared container",
        RuntimePlacement::KubernetesPod => "Kubernetes pod",
        RuntimePlacement::VirtualMachine => "Virtual machine",
    }
}

/// Display name for how an orchestrator starts and supervises each harness process.
pub fn execution_mechanism_label(mechanism: ExecutionMechanism) -> &'static str {
    match mechanism {
        ExecutionMechanism::LocalProcess => "Local process",
        ExecutionMechanism::DockerContainer => "Docker container",
        ExecutionMechanism::PodmanContainer => "Podman container",
        ExecutionMechanism::FiremageVm => "Firemage VM",
        ExecutionMechanism::KubernetesPod => "Kubernetes pod",
        ExecutionMechanism::LibvirtVm => "libvirt / QEMU VM",
        ExecutionMechanism::FirecrackerVm => "Firecracker microVM",
        ExecutionMechanism::BwrapSandbox => "Bubblewrap sandbox",
    }
}

/// Display name for the OS user identity mode reported by an orchestrator.
pub fn harness_identity_label(mode: HarnessIdentityMode) -> &'static str {
    match mode {
        HarnessIdentityMode::CurrentUser => "Current user",
        HarnessIdentityMode::AllowlistedUser => "Allowlisted user",
        HarnessIdentityMode::ContainerUser => "Container user",
        HarnessIdentityMode::GuestUser => "Guest user",
    }
}

/// Display name for the boundary at which runtime controls are enforced.
pub fn enforcement_scope_label(scope: EnforcementScope) -> &'static str {
    match scope {
        EnforcementScope::None => "None",
        EnforcementScope::Process => "Process",
        EnforcementScope::Container => "Container",
        EnforcementScope::VirtualMachine => "Virtual machine",
    }
}

/// Format an on-demand template for `<option>` labels across pickers.
pub fn format_template_option(template: &WorkerTemplate) -> String {
    let provisioner = worker_provisioner_label(template);
    match template.runtime_backend {
        Some(runtime) => format!(
            "{} · {} ({} runtime)",
            template.id,
            provisioner,
            runtime_backend_label(runtime)
        ),
        None => format!("{} · {} · on demand", template.id, provisioner),
    }
}

/// Format a concise metadata summary for a selected on-demand orchestrator template.
pub fn format_template_summary(template: &WorkerTemplate) -> String {
    let provisioner = worker_provisioner_label(template);
    let minutes = template.lifetime_seconds.div_ceil(60);
    match template.runtime_backend {
        Some(runtime) => format!(
            "Provisioned on {} · {} runtime · {} capacity · {}m TTL",
            provisioner,
            runtime_backend_label(runtime),
            template.capacity,
            minutes
        ),
        None => format!(
            "Provisioned on {} · {} capacity · {}m TTL",
            provisioner, template.capacity, minutes
        ),
    }
}
