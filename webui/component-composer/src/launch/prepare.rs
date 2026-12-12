use crate::worker::WorkerTarget;
use dioxus::prelude::*;
use gatehouse_wire::{ActorId, StartSessionEnvelope};
use mochiba_webui_component_composer_controls::credential_picker::Binding;
use mochiba_webui_component_composer_controls::launch_configuration::Catalogs;
use mochiba_webui_component_composer_controls::session_launch::Selection;
use mochiba_webui_component_workspace_picker::{self as wp, LaunchWorkspace, WorkspaceCatalog};

pub(crate) type PriorLaunch = (
    WorkerTarget,
    StartSessionEnvelope,
    Vec<Binding>,
    String,
    LaunchWorkspace,
);

pub(crate) struct Launch<'a> {
    pub actor: ActorId,
    pub selection: Selection,
    pub template: Option<String>,
    pub workspace: &'a str,
    pub is_account_valid: bool,
    pub credentials: &'a [Binding],
    pub account: &'a str,
}

impl Launch<'_> {
    pub fn prepare(
        self,
        catalogs: Catalogs,
        network_policies: Option<
            &[gatehouse_webui_api::Versioned<gatehouse_wire::NetworkPolicyDefinition>],
        >,
        workspace_catalog: WorkspaceCatalog,
        mut launch_attempt: Signal<Option<PriorLaunch>>,
    ) -> Result<(WorkerTarget, StartSessionEnvelope, LaunchWorkspace), String> {
        let Self {
            actor,
            selection,
            template,
            workspace,
            is_account_valid,
            credentials,
            account,
        } = self;
        if *catalogs.state().peek() != UseResourceState::Ready {
            return Err("Session configuration is still loading.".into());
        }
        if !is_account_valid {
            return Err("Choose an available provider account before starting.".into());
        }
        let read = catalogs.read();
        let (profiles, machines) = match read.as_ref() {
            Some(Ok(catalogs)) => catalogs,
            Some(Err(failure)) => {
                return Err(format!("Could not load session configuration: {failure}"));
            }
            None => {
                return Err("Session configuration is still loading.".into());
            }
        };
        let Some(profile) = profiles.iter().find(|row| row.id == selection.profile_id) else {
            return Err("Choose an available profile.".into());
        };
        if *workspace_catalog.state().peek() != UseResourceState::Ready {
            return Err("Workspaces are still loading.".into());
        }
        let workspace_read = workspace_catalog.read();
        let Some(Ok(workspaces)) = workspace_read.as_ref() else {
            return Err("Could not load workspaces. Refresh setup before starting.".into());
        };
        if !workspace.is_empty()
            && !gatehouse_webui_api::managed_workspace_profiles(
                profiles.iter().map(|row| &row.value),
            )
            .contains(&profile.value.id)
        {
            return Err("Managed workspaces require a supported profile target. Choose Profile folder or a compatible profile.".into());
        }
        let available_machines = machines
            .iter()
            .map(|row| row.value.clone())
            .collect::<Vec<_>>();
        ensure_workspace_launchable(
            workspace,
            &profile.value,
            profiles,
            &available_machines,
            &workspaces.rows,
            &workspaces.git,
        )?;
        let launch_workspace = wp::resolve(
            workspace,
            profile.value.id,
            &workspaces.rows,
            &available_machines,
        )?;
        let (machine, mut envelope) = crate::worker::select_with_policies(
            actor,
            profiles,
            machines,
            network_policies,
            selection,
            &launch_workspace,
            template,
        )?;
        if let Some((prior_machine, prior, prior_credentials, prior_account, prior_workspace)) =
            launch_attempt()
        {
            let mut comparable = envelope.request.clone();
            comparable.session_id = prior.request.session_id;
            if (launch_workspace != LaunchWorkspace::ProfileFolder || prior_machine == machine)
                && comparable == prior.request
                && prior_credentials == credentials
                && prior_account == account
                && prior_workspace == launch_workspace
            {
                envelope = prior;
            }
        }
        launch_attempt.set(Some((
            machine.clone(),
            envelope.clone(),
            credentials.to_vec(),
            account.to_owned(),
            launch_workspace.clone(),
        )));
        Ok((machine, envelope, launch_workspace))
    }
}

fn ensure_workspace_launchable(
    workspace: &str,
    profile: &gatehouse_webui_api::Profile,
    profiles: &[gatehouse_webui_api::Document<gatehouse_webui_api::Profile>],
    available_machines: &[gatehouse_webui_api::Machine],
    rows: &[gatehouse_webui_api::Versioned<gatehouse_webui_api::workspace::Workspace>],
    git_support: &std::collections::BTreeMap<
        String,
        Result<gatehouse_webui_api::WorkspaceGitSupport, gatehouse_webui_api::ApiError>,
    >,
) -> Result<(), String> {
    let Some(row) = rows.iter().find(|row| row.value.id == workspace) else {
        return Ok(());
    };
    if matches!(
        row.value.source,
        gatehouse_webui_api::workspace::WorkspaceSource::LocalDirectory { .. }
    ) && !profile.execution.is_worker_identity()
    {
        return Err(
            "Local directory workspaces require a local process or Firemage guest using the orchestrator identity."
                .into(),
        );
    }
    if let Some(reason) = gatehouse_webui_api::workspace_placement_unavailable(
        Some(profile.id),
        available_machines,
        git_support.get(&row.value.id),
    ) {
        return Err(reason.into());
    }
    if let Some(reason) = gatehouse_webui_api::git_workspace_unavailable(
        &row.value,
        Some(profile.id),
        available_machines,
        &gatehouse_webui_api::managed_workspace_profiles(profiles.iter().map(|row| &row.value)),
        git_support.get(&row.value.id),
    ) {
        return Err(reason.into());
    }
    Ok(())
}
