use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, Client,
    workspace::{Durability, PromoteWorkspace},
};
use gatehouse_wire::{ActorId, SessionId};

#[component]
pub(crate) fn WorkspaceHeader(client: Client, actor: ActorId, session: SessionId) -> Element {
    let lookup = client.clone();
    let mut workspace = use_resource(move || {
        let client = lookup.clone();
        async move { client.session_workspace(session).await }
    });
    let mut keeping = use_signal(|| false);
    let mut name = use_signal(String::new);
    let mut pending = use_signal(|| false);
    let mut error = use_signal(String::new);
    rsx! {
        style { {include_str!("workspace-header.css")} }
        match workspace.read().as_ref() {
            Some(Ok(Some(record))) => {
                let id = record.value.id.clone();
                let submit_id = id.clone();
                let label = record.value.label.clone();
                let revision = record.revision;
                let is_scratch = record.value.durability == Durability::Scratch;
                let is_owner = record.value.owner_id == actor;
                rsx! {
                    div { class: "workspace-identity",
                        div { class: "workspace-identity-name", strong { "{record.value.label}" }
                            small { match record.value.durability { Durability::Scratch => "Scratch", Durability::Persistent => "Persistent", Durability::Borrowed => "Orchestrator folder" } }
                        }
                        details { class: "workspace-identity-menu",
                            summary { aria_label: "Workspace actions", title: "Workspace actions", "⋯" }
                            div { class: "workspace-identity-actions",
                                a { href: "/settings/workspaces/{id}", target: "_blank", rel: "noopener", "Workspace details ↗" }
                                if is_scratch && is_owner {
                                    button { r#type: "button", onclick: move |_| { name.set(label.clone()); keeping.set(true); error.set(String::new()); }, "Keep workspace" }
                                }
                            }
                        }
                    }
                    if keeping() {
                        form { class: "workspace-keep", onsubmit: move |event| {
                            event.prevent_default();
                            if pending() { return; }
                            pending.set(true);
                            let api = client.clone();
                            let id = submit_id.clone();
                            let request = PromoteWorkspace { expected_revision: revision, label: name().trim().into() };
                            spawn(async move {
                                match api.promote_workspace(&id, &request).await {
                                    Ok(_) => { keeping.set(false); workspace.restart(); }
                                    Err(failure) => error.set(failure.to_string()),
                                }
                                pending.set(false);
                            });
                        },
                            label { "Workspace name" input { aria_label: "Keep workspace name", value: name(), maxlength: 128, required: true, disabled: pending(), oninput: move |event| name.set(event.value()) } }
                            p { "Keep these files on their current storage after this session." }
                            if !error().is_empty() { p { class: "error", role: "alert", "{error}" } }
                            div { button { class: "primary", r#type: "submit", disabled: pending(), "Keep workspace" }
                                button { r#type: "button", disabled: pending(), onclick: move |_| keeping.set(false), "Cancel" }
                            }
                        }
                    }
                }
            }
            Some(Ok(None) | Err(ApiError::NotFound)) => rsx! {},
            Some(Err(failure)) => rsx! { div { class: "workspace-identity-error", small { "Workspace details: {failure}" } button { onclick: move |_| workspace.restart(), "Retry" } } },
            None => rsx! {},
        }
    }
}
