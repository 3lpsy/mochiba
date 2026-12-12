use dioxus::prelude::*;
use gatehouse_webui_api::{Client, Principal};
use mochiba_webui_settings_core::navigation::Route;
#[component]
pub fn Workspaces(
    client: Client,
    principal: Principal,
    route: Route,
    onnavigate: EventHandler<Route>,
) -> Element {
    let api = client.clone();
    let mut rows = use_resource(move || {
        let api = api.clone();
        async move { api.workspaces().await }
    });
    let mut filter = use_signal(String::new);
    let selected = mochiba_webui_settings_core::record_page::selected_id(&route).map(str::to_owned);
    if selected.as_deref() == Some("new") {
        return rsx! {super::form::WorkspaceForm{key:"{selected:?}",client,principal,existing:None,ondone:move |id|{rows.restart();onnavigate.call(Route::Record{page:"workspaces".into(),id});},oncancel:move |()|onnavigate.call(Route::Page("workspaces".into()))}};
    }
    if let Some(id) = selected {
        return match &*rows.read_unchecked() {
            None => rsx! {p{role:"status","Loading workspace…"}},
            Some(Err(error)) => {
                rsx! {p{role:"alert","{error}"}button{onclick:move |_|rows.restart(),"Retry"}}
            }
            Some(Ok(values)) => match values.iter().find(|row| row.value.id == id) {
                None => {
                    rsx! {p{role:"alert","This workspace is unavailable or you no longer have access."}button{onclick:move |_|onnavigate.call(Route::Page("workspaces".into())),"Back to workspaces"}}
                }
                Some(row) if mochiba_webui_settings_core::record_page::is_editing(&route) => {
                    if principal.is_admin || principal.actor_id == row.value.owner_id {
                        rsx! {super::form::WorkspaceForm{key:"{id}-{row.revision}",client,principal,existing:Some(row.clone()),ondone:move |id|{rows.restart();onnavigate.call(Route::Record{page:"workspaces".into(),id});},oncancel:move |()|onnavigate.call(Route::Record{page:"workspaces".into(),id:id.clone()})}}
                    } else {
                        rsx! {p{role:"alert","Only the owner or an administrator can edit this workspace."}}
                    }
                }
                Some(row) => {
                    rsx! {super::detail::WorkspaceDetail{key:"{id}-{row.revision}",client,principal,row:row.clone(),onnavigate,onchange:move |()|rows.restart()}}
                }
            },
        };
    }
    rsx! {
    div{class:"settings-heading",h2{"Workspaces"}button{class:"primary",onclick:move |_|onnavigate.call(Route::Record{page:"workspaces".into(),id:"new".into()}),"New workspace"}}
    p{"Reusable project files, independent of agent profiles."}
    label{class:"workspace-search","Find a workspace" input{r#type:"search",value:filter(),oninput:move |event|filter.set(event.value()),placeholder:"Search by name"}}
    match &*rows.read_unchecked(){None=>rsx!{p{role:"status","Loading workspaces…"}},Some(Err(error))=>rsx!{p{role:"alert","{error}"}button{onclick:move |_|rows.restart(),"Retry"}},Some(Ok(values))=>rsx!{
    if values.is_empty(){p{class:"settings-empty","No workspaces yet. Create persistent files, start with Git, or connect an orchestrator folder."}}
    else if !values.iter().any(|row|row.value.label.to_lowercase().contains(&filter().to_lowercase())){p{role:"status","No matching workspaces."}}
    ul{class:"settings-list",for row in values.iter().filter(|row|row.value.label.to_lowercase().contains(&filter().to_lowercase())){mochiba_webui_settings_core::record_page::RecordLink{title:row.value.label.clone(),subtitle:format!("{} · {} · {}",super::model::source_label(&row.value),if row.value.enabled{"Enabled"}else{"Disabled"},if row.value.owner_id==principal.actor_id{"Owned by you"}else{"Shared"}),route:Route::Record{page:"workspaces".into(),id:row.value.id.clone()},onnavigate}}}}
    }
    }
}
