use crate::{
    WorkspaceService as _,
    access::ensure_workspace_references,
    placement_select::{
        choose_shared_storage_machine, choose_workspace_machine, shared_storage_path,
    },
};
use gatehouse_store::Change;
use gatehouse_wire::{RequestId, StartSessionEnvelope};
use gatehouse_workspace::{PlacementPolicy, Workspace, WorkspacePlacement, WorkspaceSource};
use mochiba_networking::NetworkValidation as _;
use mochiba_state::{Gatehouse, Machine, Principal, Profile, ServerError, service::change};
use serde::{Deserialize, Serialize};
use std::future::Future;

#[derive(Clone, Serialize, Deserialize)]
pub struct StoredPlacement {
    pub placement: WorkspacePlacement,
    pub is_ready: bool,
}
pub trait WorkspacePlacementService {
    fn prepared_workspace_placement(
        &self,
        actor: &Principal,
        id: &str,
    ) -> impl Future<Output = Result<Option<WorkspacePlacement>, ServerError>> + Send;
    fn acknowledge_workspace_placement(
        &self,
        message: &orch_control::ServerMessage,
        is_success: bool,
        failure: Option<orch_control::AssignmentFailure>,
    ) -> impl Future<Output = Result<Vec<Change>, ServerError>> + Send;
}

impl WorkspacePlacementService for Gatehouse {
    async fn prepared_workspace_placement(
        &self,
        actor: &Principal,
        id: &str,
    ) -> Result<Option<WorkspacePlacement>, ServerError> {
        self.workspace(actor, id).await?;
        self.store
            .get("workspace_placements", id)
            .await?
            .map(|row| {
                serde_json::from_value::<StoredPlacement>(row.value)
                    .map(|stored| stored.placement)
                    .map_err(|_| ServerError::Unavailable)
            })
            .transpose()
    }
    async fn acknowledge_workspace_placement(
        &self,
        message: &orch_control::ServerMessage,
        is_success: bool,
        failure: Option<orch_control::AssignmentFailure>,
    ) -> Result<Vec<Change>, ServerError> {
        let mut changes = Vec::new();
        let released = match message {
            orch_control::ServerMessage::Command { envelope, .. }
                if is_success
                    && matches!(envelope.command, gatehouse_wire::HarnessCommand::Terminate) =>
            {
                Some(envelope.session_id)
            }
            orch_control::ServerMessage::Start { envelope, .. }
                if !is_success
                    && matches!(
                        failure,
                        Some(
                            orch_control::AssignmentFailure::Expired
                                | orch_control::AssignmentFailure::CapacityExhausted
                                | orch_control::AssignmentFailure::CredentialAccess
                                | orch_control::AssignmentFailure::AssetDelivery
                        )
                    ) =>
            {
                Some(envelope.request.session_id)
            }
            _ => None,
        };
        if let Some(id) = released
            && self
                .store
                .get("session_releases", &id.to_string())
                .await?
                .is_none()
        {
            changes.push(change("session_releases", &id.to_string(), None, &true)?);
        }
        let orch_control::ServerMessage::Start {
            workspace: Some(binding),
            ..
        } = message
        else {
            return Ok(changes);
        };
        if !is_success || binding.git.is_some() {
            return Ok(changes);
        }
        let (doc, mut stored): (_, StoredPlacement) = self
            .document("workspace_placements", &binding.workspace_id)
            .await?;
        if stored.placement.id != binding.placement_id
            || stored.placement.generation != binding.generation
        {
            return Err(ServerError::Conflict);
        }
        if stored.is_ready {
            return Ok(vec![]);
        }
        stored.is_ready = true;
        Ok(vec![change(
            "workspace_placements",
            &binding.workspace_id,
            Some(doc.revision),
            &stored,
        )?])
    }
}
pub(super) async fn workspace_placement(
    server: &Gatehouse,
    actor: &Principal,
    value: &Workspace,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    target: Option<&str>,
) -> Result<(StoredPlacement, Vec<Change>), ServerError> {
    if let Some(row) = server.store.get("workspace_placements", &value.id).await? {
        let stored: StoredPlacement =
            serde_json::from_value(row.value).map_err(|_| ServerError::Unavailable)?;
        if let PlacementPolicy::SharedStorage { storage_id } = &value.placement {
            return reuse_shared_placement(
                server,
                actor,
                value,
                profile,
                envelope,
                target,
                storage_id,
                row.revision,
                stored,
            )
            .await;
        }
        if target.is_some_and(|id| id != stored.placement.machine_id) {
            return Err(ServerError::Conflict);
        }
        let (_, machine): (_, Machine) = server
            .document("machines", &stored.placement.machine_id)
            .await?;
        let network_caps = server
            .profile_required_network_capabilities(profile)
            .await?;
        super::admission_checks::ensure_placement_machine(
            &machine,
            profile,
            envelope,
            &network_caps,
        )?;
        server
            .ensure_profile_network_machine(profile, &machine)
            .await?;
        return Ok((stored, vec![]));
    }
    ensure_workspace_references(server, actor, value).await?;
    let machine = choose_workspace_machine(server, actor, value, profile, envelope, target).await?;
    let (path, storage_id) = match (&value.placement, &value.source) {
        (
            PlacementPolicy::SharedStorage { storage_id },
            WorkspaceSource::Empty | WorkspaceSource::Git { .. },
        ) => (
            shared_storage_path(&machine, storage_id, &value.id)?,
            Some(storage_id.clone()),
        ),
        (PlacementPolicy::SharedStorage { .. }, WorkspaceSource::LocalDirectory { .. }) => {
            return Err(ServerError::Unavailable);
        }
        (_, WorkspaceSource::Empty | WorkspaceSource::Git { .. }) => (
            std::path::Path::new(
                profile
                    .workspace_roots
                    .first()
                    .ok_or(ServerError::Invalid)?,
            )
            .join(".gatehouse-workspaces")
            .join(&value.id)
            .to_str()
            .ok_or(ServerError::Invalid)?
            .to_owned(),
            None,
        ),
        (_, WorkspaceSource::LocalDirectory { machine_id, path }) if *machine_id == machine.id => {
            (path.clone(), None)
        }
        (_, WorkspaceSource::LocalDirectory { .. }) => return Err(ServerError::Unavailable),
    };
    let stored = StoredPlacement {
        placement: WorkspacePlacement {
            id: RequestId::new().to_string(),
            workspace_id: value.id.clone(),
            machine_id: machine.id,
            path,
            storage_id,
            generation: 1,
            checked_out_commit: None,
        },
        is_ready: false,
    };
    let changes = vec![change("workspace_placements", &value.id, None, &stored)?];
    Ok((stored, changes))
}

#[allow(clippy::too_many_arguments)]
async fn reuse_shared_placement(
    server: &Gatehouse,
    actor: &Principal,
    value: &Workspace,
    profile: &Profile,
    envelope: &StartSessionEnvelope,
    target: Option<&str>,
    storage_id: &str,
    revision: u64,
    mut stored: StoredPlacement,
) -> Result<(StoredPlacement, Vec<Change>), ServerError> {
    if stored.placement.storage_id.as_deref() != Some(storage_id) {
        return Err(ServerError::Conflict);
    }
    let machine = choose_shared_storage_machine(
        server,
        actor,
        value,
        profile,
        envelope,
        storage_id,
        target,
        Some(&stored.placement.machine_id),
        !stored.is_ready,
    )
    .await?;
    let path = shared_storage_path(&machine, storage_id, &value.id)?;
    if machine.id != stored.placement.machine_id || path != stored.placement.path {
        stored.placement.machine_id = machine.id;
        stored.placement.path = path;
        stored.placement.generation = stored
            .placement
            .generation
            .checked_add(1)
            .ok_or(ServerError::Conflict)?;
        let changes = vec![change(
            "workspace_placements",
            &value.id,
            Some(revision),
            &stored,
        )?];
        return Ok((stored, changes));
    }
    Ok((stored, vec![]))
}
