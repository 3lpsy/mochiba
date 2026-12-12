use crate::machines::machine_detail_fields_at;
use crate::worker_leases::format_lease_subtitle;
use gatehouse_webui_api::{Machine, WorkerBackend, WorkerLease, WorkerLeaseState, WorkerTemplate};
use gatehouse_wire::{
    ActorId, EnforcementScope, ExecutionMechanism, HarnessIdentityMode, ProfileId, RuntimeBackend,
    RuntimePlacement, RuntimeReport,
};
use std::collections::BTreeSet;
use uuid::Uuid;

fn sample_template(
    id: &str,
    profile_id: ProfileId,
    backend: WorkerBackend,
    display_provider: Option<&str>,
    runtime_backend: Option<RuntimeBackend>,
    placement: Option<RuntimePlacement>,
) -> WorkerTemplate {
    WorkerTemplate {
        id: id.to_owned(),
        profile_id,
        backend,
        display_provider: display_provider.map(str::to_owned),
        capacity: 2,
        lifetime_seconds: 3_600,
        runtime_backend,
        placement,
        description: None,
    }
}

fn sample_templates(profile_id: ProfileId) -> Vec<WorkerTemplate> {
    vec![
        sample_template(
            "fc-pool",
            profile_id,
            WorkerBackend::Firecracker,
            None,
            Some(RuntimeBackend::Local),
            Some(RuntimePlacement::VirtualMachine),
        ),
        sample_template(
            "k8s-pool",
            profile_id,
            WorkerBackend::Kubernetes,
            None,
            None,
            None,
        ),
        sample_template(
            "docker-local",
            profile_id,
            WorkerBackend::Docker,
            None,
            Some(RuntimeBackend::Local),
            Some(RuntimePlacement::SharedContainer),
        ),
        sample_template(
            "podman-local",
            profile_id,
            WorkerBackend::Podman,
            None,
            Some(RuntimeBackend::Local),
            Some(RuntimePlacement::SharedContainer),
        ),
        sample_template(
            "ssh-linux-host",
            profile_id,
            WorkerBackend::Ssh,
            None,
            Some(RuntimeBackend::Local),
            Some(RuntimePlacement::Host),
        ),
        sample_template(
            "proxmox-vm",
            profile_id,
            WorkerBackend::External,
            Some("proxmox"),
            Some(RuntimeBackend::Docker),
            Some(RuntimePlacement::VirtualMachine),
        ),
        sample_template(
            "aws-pool",
            profile_id,
            WorkerBackend::AwsEc2,
            None,
            Some(RuntimeBackend::Docker),
            Some(RuntimePlacement::VirtualMachine),
        ),
        sample_template(
            "boat-microvm",
            profile_id,
            WorkerBackend::Boat,
            None,
            Some(RuntimeBackend::Local),
            Some(RuntimePlacement::VirtualMachine),
        ),
    ]
}

#[test]
fn lease_subtitle_includes_provisioner_runtime_state_and_remaining_minutes() {
    let profile_id = ProfileId::new();
    let templates = sample_templates(profile_id);

    let lease = WorkerLease {
        id: Uuid::now_v7(),
        owner: ActorId::new(),
        template_id: "fc-pool".to_owned(),
        profile_id,
        machine_id: "mochiba-worker-1".to_owned(),
        session_id: None,
        state: WorkerLeaseState::Ready,
        expires_at: 1_600,
    };

    for (tpl, state, expires, expected) in [
        (
            "fc-pool",
            WorkerLeaseState::Ready,
            1_600,
            &["Firecracker", "Local runtime", "Ready", "10 min remaining"][..],
        ),
        (
            "docker-local",
            WorkerLeaseState::Ready,
            1_600,
            &["Docker", "Local runtime"][..],
        ),
        (
            "podman-local",
            WorkerLeaseState::Enrolling,
            1_300,
            &["Podman", "Local runtime", "Enrolling"][..],
        ),
        (
            "aws-pool",
            WorkerLeaseState::Enrolling,
            2_800,
            &["AWS EC2", "Docker runtime", "Enrolling"][..],
        ),
        (
            "ssh-linux-host",
            WorkerLeaseState::Ready,
            1_900,
            &["SSH", "Local runtime", "Ready", "15 min remaining"][..],
        ),
        (
            "proxmox-vm",
            WorkerLeaseState::Ready,
            1_600,
            &["External (proxmox)", "Docker runtime", "Ready"][..],
        ),
        (
            "boat-microvm",
            WorkerLeaseState::Ready,
            1_900,
            &["boat.dev", "Local runtime", "Ready", "15 min remaining"][..],
        ),
    ] {
        let current = WorkerLease {
            template_id: tpl.to_owned(),
            state,
            expires_at: expires,
            ..lease.clone()
        };
        let subtitle = format_lease_subtitle(&current, &templates, 1_000.0);
        for token in expected {
            assert!(subtitle.contains(token), "{tpl}: {subtitle:?}");
        }
    }

    let no_runtime_lease = WorkerLease {
        template_id: "k8s-pool".to_owned(),
        state: WorkerLeaseState::Provisioning,
        expires_at: 1_120,
        ..lease.clone()
    };
    let k8s_subtitle = format_lease_subtitle(&no_runtime_lease, &templates, 1_000.0);
    assert!(k8s_subtitle.contains("Kubernetes"));
    assert!(!k8s_subtitle.contains("runtime"));
    assert!(k8s_subtitle.contains("Provisioning"));
    assert!(k8s_subtitle.contains("2 min remaining"));

    let unknown_tpl = WorkerLease {
        template_id: "removed-pool".to_owned(),
        state: WorkerLeaseState::Releasing,
        expires_at: 900,
        ..lease
    };
    assert_eq!(
        format_lease_subtitle(&unknown_tpl, &templates, 1_000.0),
        "Releasing · 0 min remaining"
    );
}

#[test]
fn machine_detail_fields_renders_runtime_report_and_lifecycle_statuses() {
    let machine = Machine {
        id: "worker-1".to_owned(),
        profile_id: ProfileId::new(),
        capabilities: BTreeSet::new(),
        capacity: 4,
        last_heartbeat: 1_000,
        is_revoked: false,
        is_draining: false,
        runtime_backend: Some(RuntimeBackend::Firecracker),
        runtime_report: Some(RuntimeReport {
            placement: Some(RuntimePlacement::VirtualMachine),
            mechanism: Some(ExecutionMechanism::FirecrackerVm),
            identity_mode: Some(HarnessIdentityMode::GuestUser),
            enforcement_scope: Some(EnforcementScope::VirtualMachine),
            limitations: Vec::new(),
        }),
        workspace_git_origins: BTreeSet::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: true,
        shared_storage_ids: BTreeSet::new(),
        acp_agents: Vec::new(),
    };
    let fields = machine_detail_fields_at("worker-1", &machine, "Dev".to_owned(), 1_030.0);
    assert!(fields.contains(&("ID".to_owned(), "worker-1".to_owned())));
    assert!(fields.contains(&("Profile".to_owned(), "Dev".to_owned())));
    assert!(fields.contains(&("Session capacity".to_owned(), "4".to_owned())));
    assert!(fields.contains(&(
        "Status".to_owned(),
        "Heartbeat within the last minute".to_owned()
    )));
    assert!(fields.iter().any(|(k, _)| k == "Session runtime"));
    assert!(fields.iter().any(|(k, _)| k == "Placement"));
    assert!(fields.iter().any(|(k, _)| k == "Mechanism"));
    assert!(fields.iter().any(|(k, _)| k == "Identity"));
    assert!(fields.iter().any(|(k, _)| k == "Enforcement"));

    let mut revoked = machine;
    revoked.is_revoked = true;
    revoked.runtime_report = None;
    revoked.runtime_backend = None;
    let revoked_fields = machine_detail_fields_at("worker-1", &revoked, "Dev".to_owned(), 1_500.0);
    assert!(revoked_fields.contains(&("Session runtime".to_owned(), "Unreported".to_owned())));
    assert!(revoked_fields.contains(&("Status".to_owned(), "Revoked".to_owned())));
    assert!(!revoked_fields.iter().any(|(k, _)| k == "Placement"));
}
