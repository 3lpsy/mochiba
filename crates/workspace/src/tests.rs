use crate::*;
use gatehouse_wire::{ActorId, ProfileId};

fn workspace() -> Workspace {
    Workspace {
        id: "project".into(),
        label: "Project".into(),
        owner_id: ActorId::new(),
        enabled: true,
        allowed_profiles: [ProfileId::new()].into(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Scratch,
        placement: PlacementPolicy::Eligible {
            machine_ids: std::collections::BTreeSet::default(),
        },
        transfer: TransferPolicy::default(),
    }
}

#[test]
fn local_folders_are_borrowed_and_pinned_to_their_actual_machine() {
    let mut value = workspace();
    value.source = WorkspaceSource::LocalDirectory {
        machine_id: "worker-a".into(),
        path: "/projects/app".into(),
    };
    assert!(value.ensure_valid().is_err());
    value.durability = Durability::Borrowed;
    value.placement = PlacementPolicy::Orchestrator {
        machine_id: "worker-a".into(),
    };
    value.ensure_valid().unwrap();
    for path in [
        "relative",
        "/projects/../private",
        "/projects/./app",
        "/projects//app",
        "/projects/\n",
    ] {
        value.source = WorkspaceSource::LocalDirectory {
            machine_id: "worker-a".into(),
            path: path.into(),
        };
        assert!(value.ensure_valid().is_err(), "{path:?}");
    }
}

#[test]
fn repository_credentials_are_references_and_transport_is_explicit() {
    let mut value = workspace();
    for repository in [
        "https://git.example.test/team/app.git",
        "ssh://git@git.example.test/team/app.git",
    ] {
        value.source = WorkspaceSource::Git {
            repository: repository.into(),
            reference: "main".into(),
            credential_id: Some("git-access".into()),
            acquisition: AcquisitionRoute::Gatehouse,
            ssh_known_hosts: None,
            ca_pem: None,
        };
        value.ensure_valid().unwrap();
    }
    for repository in [
        "https://token@git.example.test/app.git",
        "https://git.example.test/app.git?token=secret",
        "file:///etc/private",
        "ext::command",
        "http://git.example.test/app.git",
    ] {
        value.source = WorkspaceSource::Git {
            repository: repository.into(),
            reference: "main".into(),
            credential_id: None,
            acquisition: AcquisitionRoute::Orchestrator,
            ssh_known_hosts: None,
            ca_pem: None,
        };
        assert!(value.ensure_valid().is_err());
    }
}

#[test]
fn transfer_limits_cannot_silently_expand_into_parent_paths_or_unbounded_snapshots() {
    let mut value = TransferPolicy::default();
    value.ensure_valid().unwrap();
    value.max_file_bytes = value.max_snapshot_bytes + 1;
    assert!(value.ensure_valid().is_err());
    value = TransferPolicy::default();
    value.excludes.push("../other-project".into());
    assert!(value.ensure_valid().is_err());
    let mut value = workspace();
    value.allowed_profiles.clear();
    assert!(value.ensure_valid().is_err());
}

#[test]
fn git_recipients_bind_the_repository_path_and_references_match_acquisition_rules() {
    let mut value = workspace();
    let source = |repository: &str, reference: &str| WorkspaceSource::Git {
        repository: repository.into(),
        reference: reference.into(),
        credential_id: Some("git-access".into()),
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: None,
    };
    value.source = source("https://git.example.test/team/a.git", "main");
    let first = value.git_credential_recipient().unwrap().unwrap();
    value.source = source("https://GIT.example.test:443/team/a.git", "main");
    assert_eq!(value.git_credential_recipient().unwrap().unwrap(), first);
    value.source = source("https://git.example.test/team/b.git", "main");
    assert_ne!(value.git_credential_recipient().unwrap().unwrap(), first);
    for reference in [
        "/main",
        "@",
        "branch.lock",
        ".hidden",
        "branch/",
        "branch//child",
    ] {
        value.source = source("https://git.example.test/team/a.git", reference);
        assert!(value.ensure_valid().is_err(), "{reference}");
    }
}

#[test]
fn git_trust_fields_and_shared_storage_are_validated() {
    let mut value = workspace();
    let known = "git.example.test ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMockKeyDataForTestingOnly1234567890abcd\n";
    let cert = "-----BEGIN CERTIFICATE-----\nMCACAwEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQ==\n-----END CERTIFICATE-----\n";

    value.source = WorkspaceSource::Git {
        repository: "ssh://git@git.example.test/team/app.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: Some(known.into()),
        ca_pem: None,
    };
    value.ensure_valid().unwrap();

    value.source = WorkspaceSource::Git {
        repository: "ssh://git@git.example.test/team/app.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: Some("* ssh-ed25519 AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()),
        ca_pem: None,
    };
    assert_eq!(
        value.ensure_valid().unwrap_err().0,
        "source.ssh_known_hosts"
    );

    value.source = WorkspaceSource::Git {
        repository: "ssh://git@git.example.test/team/app.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: Some(cert.into()),
    };
    assert_eq!(value.ensure_valid().unwrap_err().0, "source.ca_pem");

    value.source = WorkspaceSource::Git {
        repository: "https://git.example.test/team/app.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: None,
        ca_pem: Some(cert.into()),
    };
    value.ensure_valid().unwrap();

    value.source = WorkspaceSource::Git {
        repository: "https://git.example.test/team/app.git".into(),
        reference: "main".into(),
        credential_id: None,
        acquisition: AcquisitionRoute::Orchestrator,
        ssh_known_hosts: Some(known.into()),
        ca_pem: None,
    };
    assert_eq!(
        value.ensure_valid().unwrap_err().0,
        "source.ssh_known_hosts"
    );

    value.source = WorkspaceSource::Empty;
    value.placement = PlacementPolicy::SharedStorage {
        storage_id: "team-nfs".into(),
    };
    value.ensure_valid().unwrap();
    value.placement = PlacementPolicy::SharedStorage {
        storage_id: "../escape".into(),
    };
    assert!(value.ensure_valid().is_err());
}
