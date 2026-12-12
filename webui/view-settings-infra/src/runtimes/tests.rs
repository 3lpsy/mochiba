use std::collections::BTreeSet;

use gatehouse_wire::{
    EnforcementScope, ExecutionMechanism, HarnessIdentityMode, RuntimeBackend, RuntimePlacement,
};
use mochiba_webui_settings_core::runtime_ids;

use super::catalog::{RUNTIMES, lookup};
use super::orchestrator::{identity_label, mechanism_label, placement_label, scope_label};
use super::view::{matching_templates, runtime_row_status};

#[test]
fn kubernetes_libvirt_and_firecracker_are_active_and_not_planned() {
    for (id, name, backend) in [
        ("kubernetes", "Kubernetes / k3s", RuntimeBackend::Kubernetes),
        ("libvirt", "libvirt / QEMU", RuntimeBackend::Libvirt),
        (
            "firecracker",
            "Firecracker microVM",
            RuntimeBackend::Firecracker,
        ),
        ("bwrap", "Bubblewrap (bwrap)", RuntimeBackend::Bwrap),
    ] {
        let runtime = lookup(id).unwrap_or_else(|| panic!("missing runtime entry {id}"));
        assert_eq!(runtime.name, name);
        assert_eq!(runtime.backend, Some(backend));
        assert_ne!(runtime.summary, "");
        assert_ne!(runtime.benefit, "");
        assert_ne!(runtime.boundary, "");
        assert_ne!(runtime.setup, "");

        assert!(
            !RUNTIMES
                .iter()
                .filter(|entry| entry.backend.is_none())
                .any(|entry| entry.id == id),
            "{id} must not appear under planned runtimes"
        );
    }
}

#[test]
fn every_catalog_entry_matches_known_runtime_ids_and_active_backends() {
    let mut ids = BTreeSet::new();
    for entry in RUNTIMES {
        assert!(ids.insert(entry.id), "duplicate runtime id {}", entry.id);
        assert!(
            runtime_ids::is_known(entry.id),
            "runtime id '{}' is missing from settings-core::runtime_ids",
            entry.id
        );
    }

    for backend in [
        RuntimeBackend::Local,
        RuntimeBackend::Docker,
        RuntimeBackend::Podman,
        RuntimeBackend::Firemage,
        RuntimeBackend::Kubernetes,
        RuntimeBackend::Libvirt,
        RuntimeBackend::Firecracker,
        RuntimeBackend::Bwrap,
    ] {
        assert!(
            RUNTIMES.iter().any(|entry| entry.backend == Some(backend)),
            "missing runtime catalog entry for {backend:?}"
        );
    }
}

#[test]
fn orchestrator_labels_format_kubernetes_libvirt_and_firecracker_report_fields() {
    assert_eq!(
        placement_label(RuntimePlacement::KubernetesPod),
        "Kubernetes pod"
    );
    assert_eq!(
        mechanism_label(ExecutionMechanism::KubernetesPod),
        "Kubernetes pod"
    );
    assert_eq!(
        identity_label(HarnessIdentityMode::ContainerUser),
        "Container user"
    );
    assert_eq!(scope_label(EnforcementScope::Container), "Container");

    assert_eq!(
        mechanism_label(ExecutionMechanism::LibvirtVm),
        "libvirt / QEMU VM"
    );
    assert_eq!(
        mechanism_label(ExecutionMechanism::FirecrackerVm),
        "Firecracker microVM"
    );
    assert_eq!(
        mechanism_label(ExecutionMechanism::BwrapSandbox),
        "Bubblewrap sandbox"
    );
    assert_eq!(identity_label(HarnessIdentityMode::GuestUser), "Guest user");
    assert_eq!(
        scope_label(EnforcementScope::VirtualMachine),
        "Virtual machine"
    );
    assert_eq!(placement_label(RuntimePlacement::Host), "Host");
}

#[test]
fn runtime_row_status_handles_all_enrolled_and_template_combinations() {
    let active = Some(RuntimeBackend::Local);
    assert_eq!(runtime_row_status(None, None, 0), "Planned");
    assert_eq!(runtime_row_status(None, Some(2), 3), "Planned");
    assert_eq!(runtime_row_status(active, None, 1), "Report unavailable");

    assert_eq!(
        runtime_row_status(active, Some(0), 0),
        "No orchestrators configured"
    );
    assert_eq!(
        runtime_row_status(active, Some(1), 0),
        "1 orchestrator configured"
    );
    assert_eq!(
        runtime_row_status(active, Some(3), 0),
        "3 orchestrators configured"
    );
    assert_eq!(
        runtime_row_status(active, Some(0), 1),
        "1 on-demand template"
    );
    assert_eq!(
        runtime_row_status(active, Some(0), 2),
        "2 on-demand templates"
    );
    assert_eq!(
        runtime_row_status(active, Some(1), 1),
        "1 orchestrator configured · 1 on-demand template"
    );
    assert_eq!(
        runtime_row_status(active, Some(2), 3),
        "2 orchestrators configured · 3 on-demand templates"
    );
}

#[test]
fn matching_templates_filters_all_eight_runtime_backends_accurately() {
    use gatehouse_webui_api::{WorkerBackend, WorkerTemplate};
    use gatehouse_wire::ProfileId;

    let profile = ProfileId::new();
    let backends = [
        (RuntimeBackend::Local, WorkerBackend::Firecracker),
        (RuntimeBackend::Docker, WorkerBackend::Docker),
        (RuntimeBackend::Podman, WorkerBackend::Podman),
        (RuntimeBackend::Kubernetes, WorkerBackend::Kubernetes),
        (RuntimeBackend::Libvirt, WorkerBackend::Libvirt),
        (RuntimeBackend::Firecracker, WorkerBackend::Firecracker),
        (RuntimeBackend::Firemage, WorkerBackend::Firemage),
        (RuntimeBackend::Bwrap, WorkerBackend::Libvirt),
    ];
    let mut templates: Vec<WorkerTemplate> = backends
        .iter()
        .enumerate()
        .map(|(idx, (runtime, provisioner))| WorkerTemplate {
            id: format!("tpl-{idx}"),
            profile_id: profile,
            backend: *provisioner,
            display_provider: None,
            capacity: 2,
            lifetime_seconds: 1_800,
            runtime_backend: Some(*runtime),
            placement: Some(RuntimePlacement::VirtualMachine),
            description: None,
        })
        .collect();
    templates.push(WorkerTemplate {
        id: "boat-microvm".into(),
        profile_id: profile,
        backend: WorkerBackend::Boat,
        display_provider: None,
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: None,
    });
    templates.push(WorkerTemplate {
        id: "tpl-unreported".into(),
        profile_id: profile,
        backend: WorkerBackend::Firemage,
        display_provider: None,
        capacity: 1,
        lifetime_seconds: 600,
        runtime_backend: None,
        placement: None,
        description: None,
    });

    for (idx, (runtime, _)) in backends.iter().enumerate() {
        let matched = matching_templates(&templates, Some(*runtime));
        if *runtime == RuntimeBackend::Local {
            assert_eq!(matched.len(), 2, "expected 2 matches for Local");
            assert!(
                matched
                    .iter()
                    .any(|tpl| tpl.id == "boat-microvm" && tpl.backend == WorkerBackend::Boat)
            );
        } else {
            assert_eq!(matched.len(), 1, "expected 1 match for {runtime:?}");
            assert_eq!(matched[0].id, format!("tpl-{idx}"));
        }
    }
    assert_eq!(matching_templates(&templates, None).len(), 0);

    templates.push(WorkerTemplate {
        id: "ssh-linux-host".into(),
        profile_id: profile,
        backend: WorkerBackend::Ssh,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::Host),
        description: None,
    });
    let local_matches = matching_templates(&templates, Some(RuntimeBackend::Local));
    assert_eq!(local_matches.len(), 3);
    assert!(
        local_matches
            .iter()
            .any(|t| t.id == "ssh-linux-host" && t.backend == WorkerBackend::Ssh)
    );
}
