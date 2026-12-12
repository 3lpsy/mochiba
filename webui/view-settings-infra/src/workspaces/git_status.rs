use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Machine, WorkspaceGitSupport};
use gatehouse_workspace::{AcquisitionRoute, Workspace, WorkspaceSource};

#[component]
pub(super) fn GitStatus(client: Client, value: Workspace, saved: bool) -> Element {
    let id = value.id.clone();
    let mut status = use_resource(move || {
        let api = client.clone();
        let id = id.clone();
        async move {
            let support = if saved {
                api.workspace_git_support(&id).await?
            } else {
                WorkspaceGitSupport {
                    gatehouse: false,
                    can_use: true,
                    git_credential_profiles: None,
                    has_ready_placement: false,
                    placement_machine_id: None,
                    placement_storage_id: None,
                }
            };
            let machines =
                mochiba_webui_settings_core::shared::catalog::<Machine>(&api, "machines")
                    .await?
                    .into_iter()
                    .map(|row| row.value)
                    .collect::<Vec<_>>();
            let profiles = mochiba_webui_settings_core::shared::catalog::<
                gatehouse_webui_api::Profile,
            >(&api, "profiles")
            .await?;
            let managed = gatehouse_webui_api::managed_workspace_profiles(
                profiles.iter().map(|row| &row.value),
            );
            Ok::<_, gatehouse_webui_api::ApiError>((support, machines, managed))
        }
    });
    let gateway_draft = !saved
        && matches!(
            &value.source,
            WorkspaceSource::Git {
                acquisition: AcquisitionRoute::Gatehouse, repository,
                ..
            } if gatehouse_wire::workspace_git_origin(repository,false).is_ok()
        );
    rsx! {div{class:"full field-help",match &*status.read_unchecked(){
        None=>rsx!{p{role:"status","Checking Git availability…"}},
        Some(Err(error))=>rsx!{p{role:"alert","Could not check Git availability: {error}"}button{r#type:"button",onclick:move |_|status.restart(),"Retry Git check"}},
        Some(Ok((support,machines,managed)))=>{
            let check=Ok(support.clone());
            let reason=gatehouse_webui_api::git_workspace_unavailable(&value,None,machines,managed,Some(&check));
            rsx!{
                p{role:"status",if gateway_draft{"Gatehouse supports HTTPS and SSH repositories enabled by an administrator. Availability is checked after save."}else if let Some(reason)=reason{"{reason}. This definition can be saved; it cannot launch with this route yet."}else if support.has_ready_placement{"Ready checkout. Future sessions reuse the existing files and commit."}else{"Git acquisition is available for this repository and placement. Access is checked again when a session starts."}}
                if saved{button{r#type:"button",onclick:move |_|status.restart(),"Refresh Git availability"}}
            }
        }
    }
    details {summary{"Enable Git acquisition"}
        p{"An administrator enables exact HTTPS or SSH origins on the service that can reach the repository. SSH origins also require pinned known_hosts (on the workspace or service)."}
        p{"For Podman or Docker Compose, set these binary configuration variables in .env and restart the development services:"}
        dl{dt{"Orchestrator origins"}dd{code{"GATEHOUSE_ORCH_WORKSPACE_GIT_ORIGINS"}}dt{"Orchestrator SSH/CA files"}dd{code{"GATEHOUSE_ORCH_WORKSPACE_GIT_SSH_KNOWN_HOSTS_FILE, GATEHOUSE_ORCH_WORKSPACE_GIT_CA_FILE"}}dt{"Gatehouse origins"}dd{code{"GATEHOUSE_WORKSPACE_GIT_ORIGINS"}}dt{"Gatehouse SSH/CA files"}dd{code{"GATEHOUSE_WORKSPACE_GIT_SSH_KNOWN_HOSTS_FILE, GATEHOUSE_WORKSPACE_GIT_CA_FILE"}}}
        p{"Use comma-separated origins, for example https://git.example.com,ssh://git.example.com. Empty disables new fetches. This does not change the agent's network permissions."}
    }
    }}
}
