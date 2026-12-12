use super::model::{SCRATCH, unavailable};
use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, Versioned, workspace::Workspace};
use gatehouse_wire::{ActorId, ProfileId};
use wasm_bindgen::JsCast;

#[derive(Clone, PartialEq)]
pub struct WorkspaceChoices {
    pub rows: Vec<Versioned<Workspace>>,
    pub git: std::collections::BTreeMap<
        String,
        Result<gatehouse_webui_api::WorkspaceGitSupport, ApiError>,
    >,
}
pub type WorkspaceCatalog = Resource<Result<WorkspaceChoices, ApiError>>;
pub fn use_workspaces(client: Client, revision: Signal<u32>) -> WorkspaceCatalog {
    use_resource(move || {
        let _ = revision();
        let client = client.clone();
        async move {
            use futures_util::{StreamExt, stream};
            let rows = client.workspaces().await?;
            let requests = rows.iter().map(|row| {
                let api = client.clone();
                let id = row.value.id.clone();
                async move {
                    let result = api.workspace_git_support(&id).await;
                    (id, result)
                }
            });
            let git = stream::iter(requests).buffer_unordered(4).collect().await;
            Ok(WorkspaceChoices { rows, git })
        }
    })
}
#[component]
pub fn WorkspacePicker(
    client: Client,
    actor_id: ActorId,
    rows: WorkspaceCatalog,
    profile: Option<ProfileId>,
    machines: Vec<gatehouse_webui_api::Machine>,
    managed_profiles: std::collections::BTreeSet<ProfileId>,
    #[props(default = true)] is_worker_identity: bool,
    mut selected: Signal<String>,
    mut refresh: Signal<u32>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut position = use_signal(String::new);
    let read = rows.read();
    let choices = read.as_ref().and_then(|result| result.as_ref().ok());
    let records = choices.map(|choices| &choices.rows);
    let is_ready = *rows.state().read() == UseResourceState::Ready && records.is_some();
    let chosen = records.and_then(|rows| rows.iter().find(|row| row.value.id == selected()));
    let reason = if selected() == SCRATCH {
        super::model::runtime_unavailable(profile, &managed_profiles)
    } else {
        chosen.and_then(|row| {
            unavailable(&row.value, profile, &machines)
                .or_else(|| {
                    gatehouse_webui_api::workspace_placement_unavailable(
                        profile,
                        &machines,
                        choices.and_then(|choices| choices.git.get(&row.value.id)),
                    )
                })
                .or_else(|| {
                    super::model::local_directory_unavailable(&row.value, is_worker_identity)
                })
                .or_else(|| super::model::runtime_unavailable(profile, &managed_profiles))
                .or_else(|| {
                    gatehouse_webui_api::git_workspace_unavailable(
                        &row.value,
                        profile,
                        &machines,
                        &managed_profiles,
                        choices.and_then(|choices| choices.git.get(&row.value.id)),
                    )
                })
        })
    };
    let label = if selected() == SCRATCH {
        "New scratch workspace"
    } else if selected().is_empty() {
        "Profile folder"
    } else {
        chosen.map_or("Selected workspace unavailable", |row| {
            row.value.label.as_str()
        })
    };
    let mut close = move || {
        if let Some(dialog) = super::popup::element("workspace-picker-popup")
            .and_then(|element| element.dyn_into::<web_sys::HtmlDialogElement>().ok())
        {
            dialog.close();
        }
        open.set(false);
        if let Some(trigger) = super::popup::element("workspace-picker-trigger") {
            let _ = trigger.focus();
        }
    };
    rsx! {div{class:"workspace-choice",
        style{{include_str!("picker.css")}}
        button{id:"workspace-picker-trigger",r#type:"button",class:"workspace-picker-trigger",aria_label:"Session workspace",aria_haspopup:"dialog",aria_expanded:open(),aria_controls:"workspace-picker-popup",disabled:!is_ready,
            onclick:move |_|{if let Some(trigger)=super::popup::element("workspace-picker-trigger"){let rect=trigger.get_bounding_client_rect();let width=web_sys::window().and_then(|window|window.inner_width().ok()).and_then(|value|value.as_f64()).unwrap_or(390.);let height=web_sys::window().and_then(|window|window.inner_height().ok()).and_then(|value|value.as_f64()).unwrap_or(800.);position.set(format!("left:{}px;bottom:{}px;max-height:{}px",rect.left().min((width-390.).max(12.)).max(12.),(height-rect.top()+8.).max(12.),(rect.top()-20.).max(100.)));}open.set(true);},
            mochiba_webui_component_icons::Icon{kind:mochiba_webui_component_icons::Glyph::Context}span{class:"workspace-picker-label","Workspace · {label}"}mochiba_webui_component_icons::Icon{kind:mochiba_webui_component_icons::Glyph::Chevron}
        }
        if let Some(row)=chosen && let Some(p)=profile && matches!(&row.value.source,gatehouse_webui_api::workspace::WorkspaceSource::Git{..}) && !row.value.id.starts_with("wt-"){
            mochiba_webui_view_settings_infra::NewWorktree{client:client.clone(),parent:row.value.id.clone(),profiles:vec![p],oncreated:move|id:String|{selected.set(id);refresh+=1;}}
        }
        if let Some(reason)=reason{small{role:"status",class:"error","{reason}. Choose a compatible profile or workspace."}}
        if let Some(Err(error))=read.as_ref(){p{class:"error",role:"alert","Could not load workspaces: {error}"}button{r#type:"button",onclick:move |_|refresh+=1,"Retry workspaces"}}
        else if !is_ready{small{role:"status","Loading workspaces…"}}
        if open(){if let Some(records)=records{super::popup::WorkspacePopup{client:client.clone(),actor_id,records:records.clone(),profile,machines:machines.clone(),managed_profiles:managed_profiles.clone(),is_worker_identity,support:choices.map(|choices|choices.git.clone()).unwrap_or_default(),selected:selected(),position:position(),onselect:move |id|{selected.set(id);close();},oncloned:move |id|{selected.set(id);refresh+=1;close();},onclose:move |()|close()}}}
    }}
}
