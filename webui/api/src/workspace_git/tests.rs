use super::*;
use gatehouse_wire::{ActorId, ProfileId};
use gatehouse_workspace::{Durability, TransferPolicy, WorkspaceAccess};
use std::collections::BTreeSet;
fn fixtures() -> (Workspace, Machine, WorkspaceGitSupport) {
    let profile = ProfileId::new();
    let workspace = Workspace {
        id: "repo".into(),
        label: "Repository".into(),
        owner_id: ActorId::new(),
        enabled: true,
        allowed_profiles: BTreeSet::from([profile]),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Git {
            repository: "https://example.com/team/repo.git".into(),
            reference: "HEAD".into(),
            credential_id: None,
            acquisition: AcquisitionRoute::Orchestrator,
            ssh_known_hosts: None,
            ca_pem: None,
        },
        durability: Durability::Persistent,
        placement: PlacementPolicy::Eligible {
            machine_ids: BTreeSet::new(),
        },
        transfer: TransferPolicy::default(),
    };
    let machine = Machine {
        runtime_backend: None,
        runtime_report: None,
        id: "worker".into(),
        profile_id: profile,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: 1,
        capacity: 1,
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_ids: BTreeSet::new(),
        capabilities: BTreeSet::new(),
        workspace_git_origins: BTreeSet::from(["https://example.com".into()]),
        acp_agents: Vec::new(),
    };
    (
        workspace,
        machine,
        WorkspaceGitSupport {
            gatehouse: false,
            can_use: true,
            git_credential_profiles: None,
            has_ready_placement: false,
            placement_machine_id: None,
            placement_storage_id: None,
        },
    )
}
#[test]
fn checks_are_required_and_origins_and_profiles_are_exact() {
    let (workspace, machine, support) = fixtures();
    let profile = machine.profile_id;
    let managed = BTreeSet::from([profile]);
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &BTreeSet::new(),
            Some(&Ok(support.clone()))
        )
        .unwrap()
        .contains("supported profile target")
    );

    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            None
        )
        .unwrap()
        .contains("Checking")
    );
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Err(ApiError::Forbidden))
        )
        .unwrap()
        .contains("failed")
    );
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_none()
    );
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(ProfileId::new()),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    let mut unrelated = machine;
    unrelated.workspace_git_origins = BTreeSet::from(["https://other.example.com:443".into()]);
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            &[unrelated],
            &managed,
            Some(&Ok(support))
        )
        .is_some()
    );
}
#[test]
fn private_gatehouse_and_retained_checkout_have_distinct_requirements() {
    let (mut workspace, machine, mut support) = fixtures();
    let managed = BTreeSet::from([machine.profile_id]);
    support.git_credential_profiles = Some(vec![machine.profile_id]);
    if let WorkspaceSource::Git { credential_id, .. } = &mut workspace.source {
        *credential_id = Some("private-token".into());
    }
    assert!(
        git_workspace_unavailable(
            &workspace,
            None,
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .unwrap()
        .contains("private repository")
    );
    if let WorkspaceSource::Git { acquisition, .. } = &mut workspace.source {
        *acquisition = AcquisitionRoute::Gatehouse;
    }
    assert!(
        git_workspace_unavailable(
            &workspace,
            None,
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    support.gatehouse = true;
    assert!(
        git_workspace_unavailable(
            &workspace,
            None,
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_none()
    );
    support.gatehouse = false;
    support.has_ready_placement = true;
    support.placement_machine_id = Some(machine.id.clone());
    assert!(
        git_workspace_unavailable(&workspace, None, &[machine], &managed, Some(&Ok(support)))
            .is_none()
    );
}

#[test]
fn private_orchestrator_requires_flag_and_pinned_profile_matches() {
    let (mut workspace, mut machine, mut support) = fixtures();
    let profile = machine.profile_id;
    let managed = BTreeSet::from([profile]);
    support.git_credential_profiles = Some(vec![profile]);
    if let WorkspaceSource::Git { credential_id, .. } = &mut workspace.source {
        *credential_id = Some("token".into());
    }
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    machine.is_workspace_git_credentials_available = true;
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_none()
    );
    support.has_ready_placement = true;
    support.placement_machine_id = Some(machine.id.clone());
    assert!(
        workspace_placement_unavailable(
            Some(ProfileId::new()),
            std::slice::from_ref(&machine),
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    assert!(
        workspace_placement_unavailable(Some(profile), &[machine], Some(&Ok(support))).is_none()
    );
}

#[test]
fn visibility_does_not_grant_workspace_or_git_secret_use() {
    let (mut workspace, machine, mut support) = fixtures();
    let profile = machine.profile_id;
    let managed = BTreeSet::from([profile]);
    support.can_use = false;
    assert!(
        workspace_placement_unavailable(
            Some(profile),
            std::slice::from_ref(&machine),
            Some(&Ok(support.clone()))
        )
        .unwrap()
        .contains("not been granted")
    );
    support.can_use = true;
    if let WorkspaceSource::Git {
        credential_id,
        acquisition,
        ..
    } = &mut workspace.source
    {
        *credential_id = Some("token".into());
        *acquisition = AcquisitionRoute::Gatehouse;
    }
    support.gatehouse = true;
    support.git_credential_profiles = Some(vec![]);
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support))
        )
        .unwrap()
        .contains("Git secret use")
    );
}

#[test]
fn ssh_and_shared_storage_availability_require_known_hosts_and_mount() {
    let (mut workspace, mut machine, support) = fixtures();
    let profile = machine.profile_id;
    let managed = BTreeSet::from([profile]);
    workspace.source = WorkspaceSource::Git {
        repository: "ssh://git@example.com/team/repo.git".into(),
        reference: "HEAD".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    workspace.placement = PlacementPolicy::SharedStorage {
        storage_id: "team-nfs".into(),
    };
    machine.workspace_git_origins = BTreeSet::from(["ssh://example.com".into()]);
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    machine.shared_storage_ids.insert("team-nfs".into());
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    machine.is_workspace_git_ssh_known_hosts_available = true;
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support))
        )
        .is_none()
    );
}

#[test]
fn non_local_targets_allow_managed_workspaces_and_require_staged_git_support() {
    use gatehouse_wire::{
        AgentToolPolicy, ExecutionTarget, RuntimeBackend, RuntimeConstraints, SessionIdentity,
    };

    let make_profile = |execution| crate::Profile {
        id: ProfileId::new(),
        name: "Target".into(),
        harnesses: BTreeSet::new(),
        workspace_roots: vec![],
        execution,
        runtime: RuntimeConstraints::default(),
        enabled: true,
        max_sessions: 2,
        allowed_actions: BTreeSet::new(),
        approval_policies: BTreeSet::new(),
        skill_ids: BTreeSet::new(),
        secret_bindings: vec![],
        tunnel_ids: BTreeSet::new(),
        allowed_mcp_server_ids: BTreeSet::new(),
        acp_agent_ids: BTreeSet::new(),
        assets: vec![],
        agent_tools: AgentToolPolicy::default(),
    };
    let digest = format!("registry.example/agent@sha256:{}", "a".repeat(64));
    let profiles = [
        make_profile(ExecutionTarget::Local {
            identity: SessionIdentity::Daemon,
        }),
        make_profile(ExecutionTarget::Docker {
            image: digest.clone(),
            uid: 1000,
            gid: 1000,
        }),
        make_profile(ExecutionTarget::Podman {
            image: digest.clone(),
            uid: 1000,
            gid: 1000,
        }),
        make_profile(ExecutionTarget::Kubernetes {
            image: digest,
            uid: 10001,
            gid: 10001,
        }),
        make_profile(ExecutionTarget::Libvirt {
            image: None,
            uid: 1000,
            gid: 1000,
        }),
        make_profile(ExecutionTarget::Firecracker {
            image: None,
            uid: 1000,
            gid: 1000,
        }),
    ];
    let managed = managed_workspace_profiles(profiles.iter());
    assert_eq!(managed.len(), profiles.len());

    let (workspace, mut machine, support) = fixtures();
    let profile = machine.profile_id;
    let managed = BTreeSet::from([profile]);
    machine.runtime_backend = Some(RuntimeBackend::Kubernetes);
    machine.supports_staged_git_workspaces = false;
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support.clone()))
        )
        .is_some()
    );
    machine.supports_staged_git_workspaces = true;
    assert!(
        git_workspace_unavailable(
            &workspace,
            Some(profile),
            std::slice::from_ref(&machine),
            &managed,
            Some(&Ok(support))
        )
        .is_none()
    );
}
