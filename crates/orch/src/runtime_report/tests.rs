use std::collections::BTreeSet;
use std::path::Path;

use gatehouse_wire::{
    EnforcementScope, EnsureValid, ExecutionMechanism, HarnessIdentityMode, RuntimeCapability,
    RuntimePlacement,
};
use orch_config::{
    BackendSelection, ConfigArgs, MapEnvironment, OrchestratorConfig, PlacementSelection,
};

use super::build_runtime_report;

#[test]
fn shared_container_local_report_distinguishes_placement_from_isolation() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Local),
            placement: Some(PlacementSelection::SharedContainer),
            local_current_identity: Some(true),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let report = build_runtime_report(
        &config,
        &BTreeSet::from([RuntimeCapability::ProcessExecution]),
    );
    report.ensure_valid().unwrap();
    assert_eq!(report.placement, Some(RuntimePlacement::SharedContainer));
    assert_eq!(report.mechanism, Some(ExecutionMechanism::LocalProcess));
    assert_eq!(report.identity_mode, Some(HarnessIdentityMode::CurrentUser));
    assert_eq!(report.enforcement_scope, Some(EnforcementScope::None));
    assert!(
        report
            .limitations
            .iter()
            .any(|note| note.contains("child processes inside the orchestrator container"))
    );
}

#[test]
fn allowlisted_local_report_uses_process_scope_and_allowlisted_identity() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Local),
            placement: Some(PlacementSelection::Host),
            local_current_identity: Some(false),
            local_allowed_uids: Some(vec![2000]),
            local_allowed_gids: Some(vec![2000]),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let report = build_runtime_report(
        &config,
        &BTreeSet::from([RuntimeCapability::ProcessExecution]),
    );
    report.ensure_valid().unwrap();
    assert_eq!(report.placement, Some(RuntimePlacement::Host));
    assert_eq!(report.mechanism, Some(ExecutionMechanism::LocalProcess));
    assert_eq!(
        report.identity_mode,
        Some(HarnessIdentityMode::AllowlistedUser)
    );
    assert_eq!(report.enforcement_scope, Some(EnforcementScope::Process));
    assert_eq!(report.limitations, Vec::<String>::new());

    let report_with_tunnels = build_runtime_report(
        &config,
        &BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::ServiceTunnels,
        ]),
    );
    report_with_tunnels.ensure_valid().unwrap();
    assert!(
        report_with_tunnels
            .limitations
            .iter()
            .any(|note| note.contains("host loopback namespace"))
    );
}

#[test]
fn kubernetes_report_uses_pod_mechanism_and_honest_limitations() {
    let pinned = format!("registry.example.invalid/agent@sha256:{}", "a".repeat(64));
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Kubernetes),
            placement: Some(PlacementSelection::KubernetesPod),
            kubernetes_api_url: Some("https://k8s.example.invalid:6443".into()),
            kubernetes_default_image: Some(pinned),
            opencode_enabled: Some(false),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let report = build_runtime_report(
        &config,
        &BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
        ]),
    );
    report.ensure_valid().unwrap();
    assert_eq!(report.placement, Some(RuntimePlacement::KubernetesPod));
    assert_eq!(report.mechanism, Some(ExecutionMechanism::KubernetesPod));
    assert_eq!(
        report.identity_mode,
        Some(HarnessIdentityMode::ContainerUser)
    );
    assert_eq!(report.enforcement_scope, Some(EnforcementScope::Container));
    assert!(
        report
            .limitations
            .iter()
            .any(|n| n.contains("NetworkPolicy"))
    );
    assert!(report.limitations.iter().any(|n| n.contains("emptyDir")));
    assert!(report.limitations.iter().any(|n| n.contains("PID limits")));
}

#[test]
fn libvirt_report_advertises_vm_mechanism_guest_identity_and_unadvertised_caveats() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Libvirt),
            placement: Some(PlacementSelection::Host),
            libvirt_image_source: Some(orch_config::LibvirtImageSource::VmDisk),
            libvirt_base_disk_image: Some("/var/lib/libvirt/images/base.qcow2".into()),
            libvirt_allow_root: Some(true),
            opencode_enabled: Some(false),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let report = build_runtime_report(
        &config,
        &BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::ResourceLimits,
        ]),
    );
    report.ensure_valid().unwrap();
    assert_eq!(report.placement, Some(RuntimePlacement::Host));
    assert_eq!(report.mechanism, Some(ExecutionMechanism::LibvirtVm));
    assert_eq!(report.identity_mode, Some(HarnessIdentityMode::GuestUser));
    assert_eq!(
        report.enforcement_scope,
        Some(EnforcementScope::VirtualMachine)
    );
    assert!(
        report
            .limitations
            .iter()
            .any(|note| note.contains("network policy enforcement"))
    );
    assert!(report.limitations.iter().any(|n| n.contains("nwfilter")));
    assert!(
        report
            .limitations
            .iter()
            .any(|note| note.contains("Root guest execution"))
    );
}

#[test]
fn firecracker_report_uses_vm_scope_and_honest_limitations() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Firecracker),
            placement: Some(PlacementSelection::Host),
            opencode_enabled: Some(false),
            firecracker_kernel_image_path: Some("/var/lib/mochiba/vmlinux".into()),
            firecracker_default_image: Some(format!(
                "registry.example/agent@sha256:{}",
                "a".repeat(64)
            )),
            firecracker_allow_root: Some(true),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let report = build_runtime_report(
        &config,
        &BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::ResourceLimits,
        ]),
    );
    report.ensure_valid().unwrap();
    assert_eq!(report.placement, Some(RuntimePlacement::Host));
    assert_eq!(report.mechanism, Some(ExecutionMechanism::FirecrackerVm));
    assert_eq!(report.identity_mode, Some(HarnessIdentityMode::GuestUser));
    assert_eq!(
        report.enforcement_scope,
        Some(EnforcementScope::VirtualMachine)
    );
    assert!(
        report
            .limitations
            .iter()
            .any(|note| note.contains("jailer is not configured"))
    );
    assert!(
        report
            .limitations
            .iter()
            .any(|note| note.contains("Root guest execution is enabled"))
    );
    assert!(
        report
            .limitations
            .iter()
            .any(|note| note.contains("Host workspace bind mounts"))
    );
}

#[test]
fn bwrap_report_uses_container_scope_current_user_and_honest_caveats() {
    let config = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Bwrap),
            placement: Some(PlacementSelection::Host),
            bwrap_state_dir: Some("/tmp/bw-rpt".into()),
            bwrap_enable_netns_isolation: Some(false),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let unverified = build_runtime_report(
        &config,
        &BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::SecretIsolation,
        ]),
    );
    unverified.ensure_valid().unwrap();
    assert_eq!(unverified.placement, Some(RuntimePlacement::Host));
    assert_eq!(unverified.mechanism, Some(ExecutionMechanism::BwrapSandbox));
    assert_eq!(
        unverified.identity_mode,
        Some(HarnessIdentityMode::CurrentUser)
    );
    assert_eq!(
        unverified.enforcement_scope,
        Some(EnforcementScope::Container)
    );
    assert!(
        unverified
            .limitations
            .iter()
            .any(|note| note.contains("network policy enforcement"))
    );
    assert!(
        unverified
            .limitations
            .iter()
            .any(|note| note.contains("network namespace isolation is disabled"))
    );
    assert!(
        unverified
            .limitations
            .iter()
            .any(|note| note.contains("Interactive sandbox PTYs"))
    );
    assert!(
        unverified
            .limitations
            .iter()
            .any(|n| n.contains("RLIMIT_AS"))
    );

    let verified_cfg = OrchestratorConfig::resolve_with(
        &ConfigArgs {
            backend: Some(BackendSelection::Bwrap),
            placement: Some(PlacementSelection::Host),
            bwrap_state_dir: Some("/tmp/bw-rpt2".into()),
            ..Default::default()
        },
        &MapEnvironment::default(),
        Path::new("/tmp"),
    )
    .unwrap();
    let verified = build_runtime_report(
        &verified_cfg,
        &BTreeSet::from([
            RuntimeCapability::ProcessExecution,
            RuntimeCapability::IndependentTermination,
            RuntimeCapability::FilesystemIsolation,
            RuntimeCapability::SecretIsolation,
            RuntimeCapability::Pty,
            RuntimeCapability::NetworkIsolation,
        ]),
    );
    verified.ensure_valid().unwrap();
    assert!(
        !verified
            .limitations
            .iter()
            .any(|note| note.contains("not verified or advertised"))
    );
    assert!(
        verified
            .limitations
            .iter()
            .any(|note| note.contains("read-only host OS roots"))
    );
}
