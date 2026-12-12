use super::model::{LaunchWorkspace, SCRATCH, resolve};
use gatehouse_webui_api::{
    Versioned,
    workspace::{
        Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceAccess, WorkspaceSource,
    },
};
use gatehouse_wire::{ActorId, ProfileId};
use std::collections::BTreeSet;

fn row(profile: ProfileId) -> Versioned<Workspace> {
    Versioned {
        revision: 4,
        value: Workspace {
            id: "project".into(),
            label: "Project".into(),
            owner_id: ActorId::new(),
            enabled: true,
            allowed_profiles: BTreeSet::from([profile]),
            access: WorkspaceAccess::default(),
            source: WorkspaceSource::Empty,
            durability: Durability::Persistent,
            placement: PlacementPolicy::Eligible {
                machine_ids: BTreeSet::new(),
            },
            transfer: TransferPolicy::default(),
        },
    }
}

#[test]
fn workspace_selection_preserves_revision_and_never_falls_back_on_incompatibility() {
    let profile = ProfileId::new();
    let rows = [row(profile)];
    assert_eq!(
        resolve("project", profile, &rows, &[]).unwrap(),
        LaunchWorkspace::Saved {
            id: "project".into(),
            revision: 4
        }
    );
    assert!(
        resolve("project", ProfileId::new(), &rows, &[])
            .unwrap_err()
            .contains("Not available")
    );
    assert!(
        resolve("missing", profile, &rows, &[])
            .unwrap_err()
            .contains("selection is kept")
    );
    assert_eq!(
        resolve(SCRATCH, profile, &[], &[]).unwrap(),
        LaunchWorkspace::Scratch
    );
    assert_eq!(
        resolve("", profile, &[], &[]).unwrap(),
        LaunchWorkspace::ProfileFolder
    );
}

#[test]
fn unavailable_storage_and_disabled_definitions_cannot_launch() {
    let profile = ProfileId::new();
    let mut record = row(profile);
    record.value.enabled = false;
    assert!(resolve("project", profile, &[record.clone()], &[]).is_err());
    record.value.enabled = true;
    record.value.placement = PlacementPolicy::SharedStorage {
        storage_id: "shared".into(),
    };
    assert!(
        resolve("project", profile, &[record.clone()], &[])
            .unwrap_err()
            .contains("not mounted")
    );
    let machine = gatehouse_webui_api::Machine {
        runtime_backend: None,
        runtime_report: None,
        id: "worker-a".into(),
        profile_id: profile,
        is_revoked: false,
        is_draining: false,
        last_heartbeat: 1,
        capacity: 4,
        capabilities: BTreeSet::new(),
        workspace_git_origins: BTreeSet::new(),
        is_workspace_git_credentials_available: false,
        is_workspace_git_ssh_known_hosts_available: false,
        supports_staged_git_workspaces: false,
        shared_storage_ids: BTreeSet::from(["shared".into()]),
        acp_agents: Vec::new(),
    };
    assert_eq!(
        resolve("project", profile, &[record], &[machine]).unwrap(),
        LaunchWorkspace::Saved {
            id: "project".into(),
            revision: 4
        }
    );
}

#[test]
fn unsupported_managed_runtime_never_falls_back() {
    let profile = ProfileId::new();
    assert!(super::model::runtime_unavailable(Some(profile), &BTreeSet::new()).is_some());
    assert!(super::model::runtime_unavailable(None, &BTreeSet::from([profile])).is_some());
    assert!(super::model::runtime_unavailable(Some(profile), &BTreeSet::from([profile])).is_none());
}
