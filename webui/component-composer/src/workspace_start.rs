use gatehouse_webui_api::{
    Accepted, ApiError, Client, Revision, Versioned,
    workspace::{
        Durability, PlacementPolicy, TransferPolicy, Workspace, WorkspaceAccess, WorkspaceSource,
    },
};
use gatehouse_wire::StartSessionEnvelope;
use mochiba_webui_component_workspace_picker::LaunchWorkspace;
use std::collections::BTreeSet;

pub(crate) async fn start(
    client: &Client,
    envelope: &StartSessionEnvelope,
    workspace: &LaunchWorkspace,
    account: &str,
    credentials: &[mochiba_webui_component_composer_controls::credential_picker::Binding],
    machine: Option<String>,
) -> Result<Accepted, ApiError> {
    let (id, revision) = match workspace {
        LaunchWorkspace::Saved { id, revision } => (id.clone(), *revision),
        LaunchWorkspace::Scratch => {
            let placement = machine.map_or_else(
                || PlacementPolicy::Eligible {
                    machine_ids: BTreeSet::new(),
                },
                |machine_id| PlacementPolicy::Orchestrator { machine_id },
            );
            let record = ensure_scratch(client, envelope, placement).await?;
            (record.value.id, record.revision)
        }
        LaunchWorkspace::ProfileFolder => return Err(ApiError::Invalid),
    };
    client
        .start_workspace(
            &id,
            &gatehouse_webui_api::WorkspaceStart {
                expected_revision: revision,
                envelope: envelope.clone(),
                account_id: (!account.is_empty()).then(|| account.into()),
                credentials: credentials
                    .iter()
                    .map(|binding| binding.lease(envelope.request.session_id))
                    .collect(),
            },
        )
        .await
}

/// The session ID makes a retried scratch launch reuse its original definition.
async fn ensure_scratch(
    client: &Client,
    envelope: &StartSessionEnvelope,
    placement: PlacementPolicy,
) -> Result<Versioned<Workspace>, ApiError> {
    let id = format!("scratch-{}", envelope.request.session_id);
    match client.workspace(&id).await {
        Ok(record) => return validate_scratch(record, envelope, &placement),
        Err(ApiError::NotFound) => {}
        Err(error) => return Err(error),
    }
    let short_id = envelope.request.session_id.to_string();
    let workspace = Workspace {
        id: id.clone(),
        label: format!("Scratch {}", &short_id[short_id.len() - 8..]),
        owner_id: envelope.actor_id,
        enabled: true,
        allowed_profiles: BTreeSet::from([envelope.request.profile_id]),
        access: WorkspaceAccess::default(),
        source: WorkspaceSource::Empty,
        durability: Durability::Scratch,
        placement: placement.clone(),
        transfer: TransferPolicy::default(),
    };
    match client
        .put_workspace(&Revision {
            expected_revision: None,
            value: workspace,
        })
        .await
    {
        Ok(record) => Ok(record),
        Err(ApiError::Conflict) => {
            validate_scratch(client.workspace(&id).await?, envelope, &placement)
        }
        Err(error) => Err(error),
    }
}

fn validate_scratch(
    record: Versioned<Workspace>,
    envelope: &StartSessionEnvelope,
    placement: &PlacementPolicy,
) -> Result<Versioned<Workspace>, ApiError> {
    let value = &record.value;
    if value.owner_id != envelope.actor_id
        || !value.enabled
        || value.source != WorkspaceSource::Empty
        || value.durability != Durability::Scratch
        || value.allowed_profiles != BTreeSet::from([envelope.request.profile_id])
        || &value.placement != placement
        || value.access != WorkspaceAccess::default()
    {
        return Err(ApiError::Conflict);
    }
    Ok(record)
}
