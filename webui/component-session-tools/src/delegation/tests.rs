use gatehouse_webui_api::{AgentTarget, WorkerBackend, WorkerTemplate};
use gatehouse_wire::{HarnessKind, ProfileId};
use mochiba_webui_provider_workbench::WorkerTarget;

use super::form::profile_templates;
use super::picker::{build_child_target, decode_target, encode_target};

#[test]
fn filters_worker_templates_to_source_profile() {
    let source_profile = ProfileId::new();
    let other_profile = ProfileId::new();
    let templates = vec![
        WorkerTemplate {
            id: "k8s-dev".into(),
            profile_id: source_profile,
            backend: WorkerBackend::Kubernetes,
            display_provider: None,
            capacity: 2,
            lifetime_seconds: 1800,
            runtime_backend: None,
            placement: None,
            description: None,
        },
        WorkerTemplate {
            id: "ssh-linux-host".into(),
            profile_id: source_profile,
            backend: WorkerBackend::Ssh,
            display_provider: None,
            capacity: 2,
            lifetime_seconds: 3600,
            runtime_backend: None,
            placement: None,
            description: None,
        },
        WorkerTemplate {
            id: "boat-microvm".into(),
            profile_id: source_profile,
            backend: WorkerBackend::Boat,
            display_provider: None,
            capacity: 4,
            lifetime_seconds: 3_600,
            runtime_backend: None,
            placement: None,
            description: None,
        },
        WorkerTemplate {
            id: "vm-other".into(),
            profile_id: other_profile,
            backend: WorkerBackend::Libvirt,
            display_provider: None,
            capacity: 1,
            lifetime_seconds: 1800,
            runtime_backend: None,
            placement: None,
            description: None,
        },
    ];

    let filtered = profile_templates(templates, source_profile);
    assert_eq!(filtered.len(), 3);
    assert_eq!(filtered[0].id, "k8s-dev");
    assert_eq!(filtered[1].id, "ssh-linux-host");
    assert_eq!(filtered[1].backend, WorkerBackend::Ssh);
    assert_eq!(filtered[2].id, "boat-microvm");
    assert_eq!(
        gatehouse_webui_api::format_template_option(&filtered[2]),
        "boat-microvm · boat.dev · on demand"
    );
}

#[test]
fn builds_strict_xor_child_target_for_registered_and_on_demand() {
    let agent = Some(AgentTarget {
        harness: HarnessKind::Claude,
        acp_agent_id: None,
        account_id: None,
        model: None,
    });

    let registered = WorkerTarget::Registered("orch-1".into());
    assert_eq!(
        decode_target(&encode_target(Some(&registered))),
        Some(registered.clone())
    );
    assert!(build_child_target(Some(registered.clone()), agent.clone(), false, "", "").is_none());
    let child = build_child_target(Some(registered), agent.clone(), false, "", "/workspace/sub")
        .expect("registered child");
    assert_eq!(child.machine_id.as_deref(), Some("orch-1"));
    assert_eq!(child.worker_template_id, None);
    assert_eq!(child.workspace_path.as_deref(), Some("/workspace/sub"));

    let on_demand = WorkerTarget::OnDemand("k8s-dev".into());
    assert_eq!(
        decode_target(&encode_target(Some(&on_demand))),
        Some(on_demand.clone())
    );
    let jit_child = build_child_target(Some(on_demand), agent, false, "", "")
        .expect("on-demand child allows blank workspace");
    assert_eq!(jit_child.machine_id, None);
    assert_eq!(jit_child.worker_template_id.as_deref(), Some("k8s-dev"));
    assert_eq!(jit_child.workspace_path, None);
}
