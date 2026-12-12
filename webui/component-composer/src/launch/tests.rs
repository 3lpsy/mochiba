use super::availability::{RuntimeAvailability, resolve_runtime_availability};
use crate::worker;
use gatehouse_webui_api::{Document, Machine, Profile, WorkerBackend, WorkerTemplate};
use gatehouse_wire::{
    ActorId, ExecutionTarget, HarnessKind, ProfileId, RuntimeBackend, RuntimeConstraints,
    RuntimePlacement,
};
use mochiba_webui_component_composer_controls::session_launch::Selection;
use mochiba_webui_component_workspace_picker::LaunchWorkspace;
use std::collections::BTreeSet;

fn sample_profile(id: ProfileId) -> Document<Profile> {
    Document {
        id: id.to_string(),
        revision: 1,
        value: Profile {
            id,
            name: "Dev".to_owned(),
            harnesses: BTreeSet::from([HarnessKind::Codex]),
            workspace_roots: vec!["/workspace".to_owned()],
            execution: ExecutionTarget::Firemage,
            runtime: RuntimeConstraints::default(),
            enabled: true,
            max_sessions: 4,
            allowed_actions: BTreeSet::new(),
            approval_policies: BTreeSet::new(),
            skill_ids: BTreeSet::new(),
            secret_bindings: Vec::new(),
            tunnel_ids: BTreeSet::new(),
            assets: Vec::new(),
            agent_tools: gatehouse_wire::AgentToolPolicy::default(),
            allowed_mcp_server_ids: BTreeSet::new(),
            acp_agent_ids: BTreeSet::new(),
        },
    }
}

fn sample_machine(profile_id: ProfileId, is_revoked: bool, is_draining: bool) -> Document<Machine> {
    Document {
        id: "machine-1".to_owned(),
        revision: 1,
        value: Machine {
            runtime_backend: Some(RuntimeBackend::Local),
            runtime_report: None,
            id: "machine-1".to_owned(),
            profile_id,
            is_revoked,
            is_draining,
            last_heartbeat: 100,
            capacity: 2,
            capabilities: BTreeSet::new(),
            workspace_git_origins: BTreeSet::new(),
            is_workspace_git_credentials_available: false,
            is_workspace_git_ssh_known_hosts_available: false,
            supports_staged_git_workspaces: false,
            shared_storage_ids: BTreeSet::new(),
            acp_agents: Vec::new(),
        },
    }
}

fn sample_template(profile_id: ProfileId) -> WorkerTemplate {
    WorkerTemplate {
        id: "jit-fc".to_owned(),
        profile_id,
        backend: WorkerBackend::Firecracker,
        display_provider: None,
        capacity: 2,
        lifetime_seconds: 1800,
        runtime_backend: Some(RuntimeBackend::Local),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: Some("Firecracker microVM orchestrator".to_owned()),
    }
}

#[test]
fn runtime_availability_distinguishes_enrolled_on_demand_and_unavailable() {
    let profile_id = ProfileId::new();
    let profiles = vec![sample_profile(profile_id)];
    let id_str = profile_id.to_string();

    // Enrolled healthy machine -> Available.
    assert_eq!(
        resolve_runtime_availability(
            &profiles,
            &[sample_machine(profile_id, false, false)],
            &[],
            &id_str,
        ),
        RuntimeAvailability::Available
    );

    // Only revoked/draining machines + matching template -> OnDemandOnly.
    assert_eq!(
        resolve_runtime_availability(
            &profiles,
            &[
                sample_machine(profile_id, true, false),
                sample_machine(profile_id, false, true),
            ],
            &[sample_template(profile_id)],
            &id_str,
        ),
        RuntimeAvailability::OnDemandOnly
    );

    // No healthy machines and no template for this profile -> Unavailable.
    assert_eq!(
        resolve_runtime_availability(
            &profiles,
            &[sample_machine(profile_id, false, true)],
            &[sample_template(ProfileId::new())],
            &id_str,
        ),
        RuntimeAvailability::Unavailable
    );

    // boat.dev template enables OnDemandOnly and formats with "boat.dev".
    let mut boat_tpl = sample_template(profile_id);
    boat_tpl.id = "boat-microvm".to_owned();
    boat_tpl.backend = WorkerBackend::Boat;
    assert_eq!(
        resolve_runtime_availability(&profiles, &[], &[boat_tpl.clone()], &id_str),
        RuntimeAvailability::OnDemandOnly
    );
    assert_eq!(
        gatehouse_webui_api::format_template_option(&boat_tpl),
        "boat-microvm · boat.dev (Local runtime)"
    );
}

#[test]
fn worker_select_rejects_saved_workspace_when_on_demand_template_is_chosen() {
    let profile_id = ProfileId::new();
    let profiles = vec![sample_profile(profile_id)];
    let selection = Selection {
        profile_id: profile_id.to_string(),
        harness: "codex".to_owned(),
        acp_agent_id: None,
        workspace: "/workspace".to_owned(),
        model: String::new(),
        is_plan_requested: false,
        approval_policy: None,
    };
    let saved = LaunchWorkspace::Saved {
        id: "ws-1".to_owned(),
        revision: 1,
    };
    let result = worker::select(
        ActorId::new(),
        &profiles,
        &[],
        selection,
        &saved,
        Some("jit-fc".to_owned()),
    );
    match result {
        Err(err) => assert!(err.contains("saved workspace"), "unexpected error: {err}"),
        Ok(_) => panic!("expected saved workspace rejection for on-demand template"),
    }
}

#[test]
fn unified_agent_options_and_reconciliation_handle_acp_and_profile_switches() {
    use super::acp::{
        decode_agent_value, encode_agent_value, format_agent_display, reconcile_agent_selection,
        unified_agent_options,
    };
    use gatehouse_wire::AcpAgentDescriptor;

    let profile_id = ProfileId::new();
    let mut profile = sample_profile(profile_id).value;
    profile.harnesses.insert(HarnessKind::Acp);
    profile
        .acp_agent_ids
        .extend(["cursor".into(), "kiro".into()]);

    let mut machine = sample_machine(profile_id, false, false).value;
    machine.acp_agents.push(AcpAgentDescriptor {
        id: "cursor".into(),
        label: "Cursor Agent".into(),
    });

    let options = unified_agent_options(&profile, std::slice::from_ref(&machine));
    assert_eq!(options[0].value, "codex");
    assert_eq!(options[0].label, "Codex");
    assert_eq!(options[1].value, "acp:cursor");
    assert_eq!(options[1].label, "Cursor Agent (ACP)");
    assert_eq!(options[2].value, "acp:kiro");
    assert_eq!(options[2].label, "kiro (ACP)");

    assert_eq!(encode_agent_value("acp", "cursor"), "acp:cursor");
    assert_eq!(
        decode_agent_value("acp:cursor"),
        ("acp".into(), "cursor".into())
    );
    assert_eq!(
        decode_agent_value("claude"),
        ("claude".into(), String::new())
    );
    assert_eq!(
        format_agent_display(
            "acp",
            "cursor",
            Some(profile_id),
            std::slice::from_ref(&machine)
        ),
        "Cursor Agent (ACP)"
    );

    // Valid ACP selection stays unchanged.
    assert_eq!(reconcile_agent_selection(&profile, "acp", "cursor"), None);

    // Switching to a profile without that ACP agent resets stale acp_agent_id.
    let mut other_profile = sample_profile(ProfileId::new()).value;
    other_profile.harnesses = BTreeSet::from([HarnessKind::Claude]);
    assert_eq!(
        reconcile_agent_selection(&other_profile, "acp", "cursor"),
        Some(("claude".into(), String::new()))
    );

    // Switching to an ACP-only profile picks its first allowlisted ACP agent.
    let mut acp_only = sample_profile(ProfileId::new()).value;
    acp_only.harnesses = BTreeSet::from([HarnessKind::Acp]);
    acp_only.acp_agent_ids = BTreeSet::from(["kiro".into()]);
    assert_eq!(
        reconcile_agent_selection(&acp_only, "acp", "cursor"),
        Some(("acp".into(), "kiro".into()))
    );

    // Stale acp_agent_id paired with a built-in harness is cleared.
    assert_eq!(
        reconcile_agent_selection(&profile, "codex", "cursor"),
        Some(("codex".into(), String::new()))
    );
}

#[test]
fn context_label_renders_external_provisioner_with_and_without_display_provider() {
    let profile_id = ProfileId::new();
    let profile = sample_profile(profile_id).value;
    let ext_named = WorkerTemplate {
        id: "proxmox-vm".to_owned(),
        profile_id,
        backend: WorkerBackend::External,
        display_provider: Some("proxmox".to_owned()),
        capacity: 4,
        lifetime_seconds: 3_600,
        runtime_backend: Some(RuntimeBackend::Docker),
        placement: Some(RuntimePlacement::VirtualMachine),
        description: None,
    };
    assert_eq!(
        crate::launch_bar::format_context_label(Some(&profile), Some(&ext_named), "codex"),
        "Dev · codex · proxmox-vm (External (proxmox) · Docker)"
    );

    let ext_unnamed = WorkerTemplate {
        display_provider: None,
        runtime_backend: None,
        ..ext_named
    };
    assert_eq!(
        crate::launch_bar::format_context_label(Some(&profile), Some(&ext_unnamed), "codex"),
        "Dev · codex · proxmox-vm (External)"
    );
}
