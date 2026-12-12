use std::collections::BTreeSet;

use gatehouse_wire::{
    EnforcementScope, ExecutionMechanism, HarnessIdentityMode, RuntimeBackend, RuntimeCapability,
    RuntimePlacement, RuntimeReport,
};

pub(super) fn runtime_report_for(
    backend: RuntimeBackend,
    capabilities: &BTreeSet<RuntimeCapability>,
) -> RuntimeReport {
    let (placement, identity_mode, enforcement_scope, mut limitations) = match backend {
        RuntimeBackend::Podman | RuntimeBackend::Docker => (
            RuntimePlacement::Host,
            HarnessIdentityMode::ContainerUser,
            EnforcementScope::Container,
            Vec::new(),
        ),
        RuntimeBackend::Kubernetes => (
            RuntimePlacement::KubernetesPod,
            HarnessIdentityMode::ContainerUser,
            EnforcementScope::Container,
            vec![
                "Pods use ephemeral emptyDir workspace and home volumes; host workspace sync and filesystem browsing are unavailable.".to_owned(),
                "Per-pod PID limits are not enforced by pod specifications alone.".to_owned(),
            ],
        ),
        RuntimeBackend::Firemage => (
            RuntimePlacement::VirtualMachine,
            HarnessIdentityMode::GuestUser,
            EnforcementScope::VirtualMachine,
            vec!["Harnesses inside one Firemage guest share its guest OS identity.".to_owned()],
        ),
        RuntimeBackend::Libvirt => (
            RuntimePlacement::Host,
            HarnessIdentityMode::GuestUser,
            EnforcementScope::VirtualMachine,
            Vec::new(),
        ),
        RuntimeBackend::Firecracker => (
            RuntimePlacement::Host,
            HarnessIdentityMode::GuestUser,
            EnforcementScope::VirtualMachine,
            vec![
                "Host workspace bind mounts and native auth file delivery into Firecracker guests are not yet supported.".to_owned(),
            ],
        ),
        RuntimeBackend::Bwrap => (
            RuntimePlacement::Host,
            HarnessIdentityMode::CurrentUser,
            EnforcementScope::Container,
            vec![
                "Bubblewrap shares the host Linux kernel and allowlisted read-only host OS roots.".to_owned(),
            ],
        ),
        RuntimeBackend::Local => (
            RuntimePlacement::Host,
            HarnessIdentityMode::CurrentUser,
            EnforcementScope::None,
            Vec::new(),
        ),
    };
    append_missing_capability_limitations(backend, capabilities, &mut limitations);
    RuntimeReport {
        placement: Some(placement),
        mechanism: Some(ExecutionMechanism::from(backend)),
        identity_mode: Some(identity_mode),
        enforcement_scope: Some(enforcement_scope),
        limitations,
    }
}

fn append_missing_capability_limitations(
    backend: RuntimeBackend,
    capabilities: &BTreeSet<RuntimeCapability>,
    limitations: &mut Vec<String>,
) {
    if !capabilities.contains(&RuntimeCapability::NetworkIsolation) {
        let note = match backend {
            RuntimeBackend::Podman | RuntimeBackend::Docker => Some(
                "Proxy-based network policy enforcement does not provide host packet isolation.",
            ),
            RuntimeBackend::Kubernetes => Some(
                "Per-session Kubernetes NetworkPolicy enforcement is not verified or advertised by this backend.",
            ),
            RuntimeBackend::Libvirt => Some(
                "Per-session network policy enforcement is not advertised by this libvirt backend.",
            ),
            RuntimeBackend::Firecracker => Some(
                "Per-session network policy enforcement is not advertised by this Firecracker backend.",
            ),
            RuntimeBackend::Bwrap => Some(
                "Per-session network policy enforcement is not verified or advertised by this bubblewrap backend.",
            ),
            RuntimeBackend::Firemage | RuntimeBackend::Local => None,
        };
        if let Some(note) = note {
            limitations.insert(0, note.to_owned());
        }
    }
    if !capabilities.contains(&RuntimeCapability::Pty) {
        let note = match backend {
            RuntimeBackend::Podman | RuntimeBackend::Docker => {
                Some("Container PTYs are not advertised by this backend.")
            }
            RuntimeBackend::Kubernetes => {
                Some("Pod PTYs are not advertised by this Kubernetes backend.")
            }
            RuntimeBackend::Libvirt => Some("VM guest PTYs are not advertised by this backend."),
            RuntimeBackend::Firecracker => {
                Some("Guest PTYs are not advertised by this Firecracker backend.")
            }
            RuntimeBackend::Bwrap => Some(
                "Interactive sandbox PTYs are not verified or advertised by this bubblewrap backend.",
            ),
            RuntimeBackend::Firemage | RuntimeBackend::Local => None,
        };
        if let Some(note) = note {
            limitations.push(note.to_owned());
        }
    }
}
