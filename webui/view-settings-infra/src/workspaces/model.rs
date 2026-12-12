use gatehouse_webui_api::{CredentialRecord, Document, Machine, Principal, Profile, TeamRecord};
use gatehouse_wire::{ActorId, CredentialPurpose, RequestId};
use gatehouse_workspace::{
    AcquisitionRoute, Durability, PlacementPolicy, Workspace, WorkspaceAccess, WorkspaceSource,
};
use serde::Deserialize;
#[derive(Clone, PartialEq, Deserialize)]
pub(super) struct User {
    pub principal: Principal,
    pub username: String,
    pub enabled: bool,
}
#[derive(Clone, PartialEq)]
pub(super) struct Options {
    pub warnings: Vec<String>,
    pub profiles: Vec<Document<Profile>>,
    pub machines: Vec<Document<Machine>>,
    pub teams: Vec<TeamRecord>,
    pub users: Vec<Document<User>>,
    pub credentials: Vec<CredentialRecord>,
}
pub(super) fn draft(owner: ActorId) -> Workspace {
    Workspace {
        id: RequestId::new().to_string(),
        label: String::new(),
        owner_id: owner,
        enabled: true,
        allowed_profiles: std::collections::BTreeSet::default(),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Persistent,
        placement: PlacementPolicy::Eligible {
            machine_ids: std::collections::BTreeSet::default(),
        },
        transfer: gatehouse_workspace::TransferPolicy::default(),
    }
}
pub(super) fn kind(value: &Workspace) -> &'static str {
    match value.source {
        WorkspaceSource::Git { .. } => "git",
        WorkspaceSource::LocalDirectory { .. } => "folder",
        WorkspaceSource::Empty if value.durability == Durability::Scratch => "scratch",
        WorkspaceSource::Empty => "persistent",
    }
}
pub(super) fn source_label(value: &Workspace) -> &'static str {
    match kind(value) {
        "git" => "Git repository",
        "folder" => "Orchestrator folder",
        "scratch" => "Scratch",
        _ => "Persistent files",
    }
}
pub(super) fn set_kind(value: &mut Workspace, kind: &str) {
    value.durability = if kind == "folder" {
        Durability::Borrowed
    } else if kind == "scratch" {
        Durability::Scratch
    } else {
        Durability::Persistent
    };
    value.source = match kind {
        "git" => WorkspaceSource::Git {
            repository: String::new(),
            reference: "HEAD".into(),
            credential_id: None,
            acquisition: AcquisitionRoute::Orchestrator,
            ssh_known_hosts: None,
            ca_pem: None,
        },
        "folder" => WorkspaceSource::LocalDirectory {
            machine_id: String::new(),
            path: String::new(),
        },
        _ => WorkspaceSource::Empty,
    };
    value.placement = if kind == "folder" {
        PlacementPolicy::Orchestrator {
            machine_id: String::new(),
        }
    } else {
        PlacementPolicy::Eligible {
            machine_ids: std::collections::BTreeSet::default(),
        }
    };
}
pub(super) fn is_credential_allowed(value: &Workspace, row: &CredentialRecord) -> bool {
    row.metadata.ai.is_none()
        && row.metadata.git.is_some()
        && row.metadata.is_active
        && value
            .allowed_profiles
            .iter()
            .all(|id| row.metadata.allowed_profiles.contains(id))
        && value
            .git_credential_recipient()
            .ok()
            .flatten()
            .is_some_and(|recipient| {
                row.metadata
                    .allowed_deliveries
                    .iter()
                    .any(|d| d.purpose == CredentialPurpose::AssetFetch && d.recipient == recipient)
            })
}
pub(super) fn ensure_form(value: &Workspace) -> Result<(), String> {
    if value.label.trim().is_empty() {
        return Err("Enter a workspace name.".into());
    }
    if value.allowed_profiles.is_empty() {
        return Err("Choose at least one allowed profile.".into());
    }
    value.ensure_valid().map_err(|error|match error.0 {"source.local_directory"=>"Choose an orchestrator and enter an absolute folder inside an allowed workspace root.","source.repository"=>"Enter an HTTPS or SSH repository URL without embedded credentials.","source.reference"=>"Enter HEAD, a valid branch or tag, or a full commit ID.","source.ssh_known_hosts"=>"Enter valid OpenSSH known_hosts lines without wildcards (SSH repositories only).","source.ca_pem"=>"Enter 1 to 16 public PEM certificates within 64 KiB (HTTPS repositories only).","transfer"=>"Check transfer limits and relative exclusion patterns.",_=>"Check the workspace fields and try again."}.into())
}
pub(super) fn message(error: gatehouse_webui_api::ApiError) -> String {
    match error{gatehouse_webui_api::ApiError::Conflict=>"This workspace changed. Reload its current configuration before saving again.".into(),gatehouse_webui_api::ApiError::Forbidden=>"Access was denied. Check profile, orchestrator, sharing, and repository-secret permissions.".into(),other=>other.to_string()}
}
