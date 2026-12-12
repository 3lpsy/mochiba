use super::model;
use gatehouse_wire::{ActorId, ProfileId};
use gatehouse_workspace::{Durability, PlacementPolicy, WorkspaceSource};
#[test]
fn source_tabs_keep_valid_lifetime_and_preserve_scope() {
    let mut workspace = model::draft(ActorId::new());
    let profile = ProfileId::new();
    workspace.allowed_profiles.insert(profile);
    workspace.label = "Project".into();
    for kind in ["git", "persistent", "folder", "scratch"] {
        model::set_kind(&mut workspace, kind);
        assert_eq!(model::kind(&workspace), kind);
        assert!(workspace.allowed_profiles.contains(&profile));
    }
    model::set_kind(&mut workspace, "folder");
    assert_eq!(workspace.durability, Durability::Borrowed);
    assert!(matches!(
        workspace.source,
        WorkspaceSource::LocalDirectory { .. }
    ));
    assert!(matches!(
        workspace.placement,
        PlacementPolicy::Orchestrator { .. }
    ));
}
#[test]
fn form_rejects_missing_scope_name_and_unsafe_folder() {
    let mut workspace = model::draft(ActorId::new());
    assert!(model::ensure_form(&workspace).unwrap_err().contains("name"));
    workspace.label = "Project".into();
    assert!(
        model::ensure_form(&workspace)
            .unwrap_err()
            .contains("profile")
    );
    workspace.allowed_profiles.insert(ProfileId::new());
    assert!(model::ensure_form(&workspace).is_ok());
    model::set_kind(&mut workspace, "folder");
    assert!(model::ensure_form(&workspace).is_err());
    workspace.source = WorkspaceSource::LocalDirectory {
        machine_id: "machine".into(),
        path: "/srv/project".into(),
    };
    workspace.placement = PlacementPolicy::Orchestrator {
        machine_id: "machine".into(),
    };
    assert!(model::ensure_form(&workspace).is_ok());

    model::set_kind(&mut workspace, "git");
    workspace.placement = PlacementPolicy::SharedStorage {
        storage_id: "team-nfs".into(),
    };
    workspace.source = WorkspaceSource::Git {
        repository: "ssh://git@git.example.invalid/team/repo.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: gatehouse_workspace::AcquisitionRoute::Orchestrator,
        ssh_known_hosts: Some(
            "git.example.invalid ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd\n"
                .into(),
        ),
        ca_pem: None,
    };
    assert!(model::ensure_form(&workspace).is_ok());

    if let WorkspaceSource::Git {
        ssh_known_hosts, ..
    } = &mut workspace.source
    {
        *ssh_known_hosts = Some("* ssh-ed25519 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
    }
    assert!(
        model::ensure_form(&workspace)
            .unwrap_err()
            .contains("known_hosts")
    );
}
