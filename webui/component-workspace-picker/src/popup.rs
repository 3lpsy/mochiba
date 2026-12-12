use super::model::{SCRATCH, unavailable};
use dioxus::prelude::*;
use gatehouse_webui_api::{
    Versioned,
    workspace::{Durability, Workspace},
};
use gatehouse_wire::{ActorId, ProfileId};
use wasm_bindgen::JsCast;

#[component]
pub(super) fn WorkspacePopup(
    client: gatehouse_webui_api::Client,
    actor_id: ActorId,
    records: Vec<Versioned<Workspace>>,
    profile: Option<ProfileId>,
    machines: Vec<gatehouse_webui_api::Machine>,
    managed_profiles: std::collections::BTreeSet<ProfileId>,
    is_worker_identity: bool,
    support: std::collections::BTreeMap<
        String,
        Result<gatehouse_webui_api::WorkspaceGitSupport, gatehouse_webui_api::ApiError>,
    >,
    selected: String,
    position: String,
    onselect: EventHandler<String>,
    oncloned: EventHandler<String>,
    onclose: EventHandler<()>,
) -> Element {
    let mut search = use_signal(String::new);
    let mut show_clone = use_signal(|| false);
    let mut error = use_signal(String::new);
    let query = search().trim().to_lowercase();
    let mut choices = vec![
        (
            String::new(),
            "Profile folder".to_owned(),
            "Use this profile's existing folder".to_owned(),
            None,
        ),
        (
            SCRATCH.to_owned(),
            "New scratch workspace".to_owned(),
            "Temporary files. Keep them later if needed.".to_owned(),
            super::model::runtime_unavailable(profile, &managed_profiles),
        ),
    ];
    choices.extend(records.iter().map(|row| {
        (
            row.value.id.clone(),
            row.value.label.clone(),
            match row.value.durability {
                Durability::Borrowed => "Existing orchestrator folder",
                Durability::Persistent => "Files kept between sessions",
                Durability::Scratch => "Temporary scratch files",
            }
            .to_owned(),
            unavailable(&row.value, profile, &machines)
                .or_else(|| {
                    gatehouse_webui_api::workspace_placement_unavailable(
                        profile,
                        &machines,
                        support.get(&row.value.id),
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
                        support.get(&row.value.id),
                    )
                }),
        )
    }));
    let choices = choices
        .into_iter()
        .filter(|(_, label, _, _)| label.to_lowercase().contains(&query))
        .collect::<Vec<_>>();
    let no_matches = choices.is_empty();
    rsx! {dialog{id:"workspace-picker-popup",class:"workspace-picker-popup",style:position,aria_label:"Choose workspace",
        onmounted:move |_|{if let Some(dialog)=element("workspace-picker-popup").and_then(|value|value.dyn_into::<web_sys::HtmlDialogElement>().ok()){let _=dialog.show_modal();}},
        oncancel:move |event|{event.prevent_default();onclose.call(());},
        div{class:"workspace-popup-heading",h3{if show_clone(){"Clone repository"}else{"Choose workspace"}}button{r#type:"button",aria_label:"Close workspace picker",onclick:move |_|onclose.call(()),"×"}}
        if show_clone() {
            super::clone_form::CloneForm {
                client,
                actor_id,
                profile,
                machines,
                oncloned: move |id| {
                    show_clone.set(false);
                    oncloned.call(id);
                },
                oncancel: move |()| show_clone.set(false),
            }
        } else {
            input{r#type:"search",aria_label:"Find a workspace",placeholder:"Find a workspace",autofocus:true,value:search(),oninput:move |event|search.set(event.value()),onkeydown:move |event|{if event.key()==Key::ArrowDown{event.prevent_default();focus_choice(0);}}}
            div{class:"workspace-popup-options",aria_label:"Workspaces",onkeydown:move |event|{if matches!(event.key(),Key::ArrowDown|Key::ArrowUp){event.prevent_default();step_choice(event.key()==Key::ArrowDown);}},
                for (id,label,detail,reason) in choices {button{key:"{id}",r#type:"button",class:if id==selected{"workspace-popup-option chosen"}else{"workspace-popup-option"},"data-workspace-id":id.clone(),aria_pressed:id==selected,disabled:reason.is_some(),onclick:move |_|onselect.call(id.clone()),
                    span{strong{"{label}"}small{if let Some(reason)=reason{"{reason}"}else{"{detail}"}}}
                    if id==selected{mochiba_webui_component_icons::Icon{kind:mochiba_webui_component_icons::Glyph::Check}}
                }}
                if no_matches{p{"No saved workspaces match this search."}}
            }
        }
        if !error().is_empty(){p{class:"error",role:"alert","{error}"}}
        footer{
            button{r#type:"button",class:"workspace-footer-action",onclick:move |_|show_clone.toggle(),if show_clone(){"Back to workspaces"}else{"Clone repository"}}
            a{href:"/settings/workspaces/new",onclick:move |event|{event.prevent_default();match mochiba_webui_settings_core::open_settings_page("workspaces/new"){Ok(())=>onclose.call(()),Err(failure)=>error.set(failure)}} ,"New workspace"}
            a{href:"/settings/workspaces",onclick:move |event|{event.prevent_default();match mochiba_webui_settings_core::open_settings_page("workspaces"){Ok(())=>onclose.call(()),Err(failure)=>error.set(failure)}},"Manage workspaces"}}
    }}
}
pub(super) fn element(id: &str) -> Option<web_sys::HtmlElement> {
    web_sys::window()?
        .document()?
        .get_element_by_id(id)?
        .dyn_into()
        .ok()
}
fn focus_choice(index: u32) {
    if let Some(list) = element("workspace-picker-popup").and_then(|dialog| {
        dialog
            .query_selector_all(".workspace-popup-option:not(:disabled)")
            .ok()
    }) && let Some(choice) = list
        .item(index)
        .and_then(|node| node.dyn_into::<web_sys::HtmlElement>().ok())
    {
        let _ = choice.focus();
    }
}
fn step_choice(forward: bool) {
    let Some(document) = web_sys::window().and_then(|window| window.document()) else {
        return;
    };
    let Some(active) = document.active_element() else {
        return;
    };
    let Ok(choices) = document
        .query_selector_all("#workspace-picker-popup .workspace-popup-option:not(:disabled)")
    else {
        return;
    };
    let count = choices.length();
    if count == 0 {
        return;
    }
    let index = (0..count)
        .find(|index| {
            choices
                .item(*index)
                .is_some_and(|node| node.is_same_node(Some(&active)))
        })
        .unwrap_or(0);
    focus_choice(if forward {
        (index + 1) % count
    } else {
        (index + count - 1) % count
    });
}
