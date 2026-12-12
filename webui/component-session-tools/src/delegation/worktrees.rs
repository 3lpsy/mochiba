use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, ProfileId};

#[component]
pub fn WorktreePicker(
    client: Client,
    profile: ProfileId,
    owner: ActorId,
    mut selected: Signal<String>,
) -> Element {
    let data = use_resource(move || {
        let api = client.clone();
        async move { api.workspaces().await }
    });
    let read = data.read();
    let Some(Ok(rows)) = read.as_ref() else {
        return rsx! {};
    };
    let trees = rows
        .iter()
        .map(|row| &row.value)
        .filter(|row| {
            row.id.starts_with("wt-")
                && row.enabled
                && row.owner_id == owner
                && row.allowed_profiles.contains(&profile)
        })
        .collect::<Vec<_>>();
    if trees.is_empty() {
        return rsx! {};
    }
    rsx! {label{"Workspace" select{value:selected(),onchange:move |e|selected.set(e.value()),option{value:"","New scratch workspace"}for row in trees{option{value:row.id.clone(),"{row.label}"}}}}}
}
