use std::collections::BTreeSet;

use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, Client, Machine,
    workspace::{AcquisitionRoute, CloneWorkspaceRequest, Durability, PlacementPolicy},
};
use gatehouse_wire::{ActorId, ProfileId, RequestId};

#[component]
pub(super) fn CloneForm(
    client: Client,
    actor_id: ActorId,
    profile: Option<ProfileId>,
    machines: Vec<Machine>,
    oncloned: EventHandler<String>,
    oncancel: EventHandler<()>,
) -> Element {
    let api = client.clone();
    let connections = use_resource(move || {
        let api = api.clone();
        async move { api.git_connections().await }
    });
    let mut selected_conn = use_signal(String::new);
    let mut branch = use_signal(|| "main".to_owned());
    let mut durability = use_signal(|| "persistent".to_owned());
    let mut placement_choice = use_signal(|| "any".to_owned());
    let mut request_id = use_signal(RequestId::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let filtered: Vec<_> = connections
        .read()
        .as_ref()
        .and_then(|res| res.as_ref().ok())
        .map(|rows| {
            rows.iter()
                .filter(|c| {
                    c.enabled && c.actor == actor_id && profile.is_none_or(|p| c.profile == p)
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();

    let first_id = filtered.first().map(|c| c.id.clone()).unwrap_or_default();
    let active_conn_id = if filtered.iter().any(|c| c.id == selected_conn()) {
        selected_conn()
    } else {
        first_id
    };
    let active_conn = filtered.iter().find(|c| c.id == active_conn_id).cloned();
    let target_profile = active_conn.as_ref().map(|c| c.profile).or(profile);
    let active_machines: Vec<_> = machines
        .iter()
        .filter(|m| {
            target_profile.is_some_and(|p| m.profile_id == p) && !m.is_revoked && !m.is_draining
        })
        .cloned()
        .collect();
    let mut storage_ids = BTreeSet::new();
    for m in &active_machines {
        for s in &m.shared_storage_ids {
            storage_ids.insert(s.clone());
        }
    }

    let submit_client = client.clone();
    let submit_machines = active_machines.clone();
    let submit_conn = active_conn.clone();
    let on_submit = move |event: FormEvent| {
        event.prevent_default();
        if busy() {
            return;
        }
        let Some(conn) = submit_conn.clone() else {
            error.set("Select a Git connection.".into());
            return;
        };
        let branch_val = branch().trim().to_owned();
        if branch_val.is_empty() {
            error.set("Enter a branch name.".into());
            return;
        }
        let placement = if placement_choice() == "any" {
            let ids: BTreeSet<String> = submit_machines.iter().map(|m| m.id.clone()).collect();
            if ids.is_empty() {
                error.set("No active orchestrator is available for this profile.".into());
                return;
            }
            PlacementPolicy::Eligible { machine_ids: ids }
        } else if let Some(sid) = placement_choice().strip_prefix("storage:") {
            PlacementPolicy::SharedStorage {
                storage_id: sid.to_owned(),
            }
        } else if let Some(mid) = placement_choice().strip_prefix("machine:") {
            PlacementPolicy::Orchestrator {
                machine_id: mid.to_owned(),
            }
        } else {
            error.set("Choose a placement target.".into());
            return;
        };
        let dur = if durability() == "scratch" {
            Durability::Scratch
        } else {
            Durability::Persistent
        };
        let req = CloneWorkspaceRequest {
            request_id: request_id(),
            connection_id: conn.id,
            branch: branch_val,
            label: Some(conn.label),
            profile_id: conn.profile,
            placement,
            durability: dur,
            acquisition: AcquisitionRoute::Gatehouse,
        };
        let api = submit_client.clone();
        busy.set(true);
        error.set(String::new());
        spawn(async move {
            match api.clone_workspace(&req).await {
                Ok(ws) => {
                    request_id.set(RequestId::new());
                    oncloned.call(ws.value.id);
                }
                Err(failure) => {
                    if failure != ApiError::Unavailable {
                        request_id.set(RequestId::new());
                    }
                    error.set(failure.to_string());
                }
            }
            busy.set(false);
        });
    };

    rsx! {
        form { class: "workspace-clone-form", onsubmit: on_submit,
            match connections.read().as_ref() {
                None => rsx! { p { role: "status", "Loading Git connections…" } },
                Some(Err(err)) => rsx! { p { class: "error", role: "alert", "{err}" } },
                Some(Ok(_)) if filtered.is_empty() => rsx! {
                    p { class: "muted", "No enabled Git connections for this profile." }
                    a {
                        href: "/settings/git-connections/new",
                        onclick: move |event| {
                            event.prevent_default();
                            if mochiba_webui_settings_core::open_settings_page("git-connections/new").is_ok() {
                                oncancel.call(());
                            }
                        },
                        "Add Git connection"
                    }
                },
                Some(Ok(_)) => rsx! {
                    label { "Git connection"
                        select { value: active_conn_id, onchange: move |e| { selected_conn.set(e.value()); request_id.set(RequestId::new()); },
                            for conn in &filtered {
                                option { key: "{conn.id}", value: "{conn.id}", "{conn.label}" }
                            }
                        }
                    }
                    label { "Branch"
                        input { required: true, value: branch(), oninput: move |e| { branch.set(e.value()); request_id.set(RequestId::new()); } }
                    }
                    label { "Durability"
                        select { value: durability(), onchange: move |e| { durability.set(e.value()); request_id.set(RequestId::new()); },
                            option { value: "persistent", "Persistent" }
                            option { value: "scratch", "Scratch" }
                        }
                    }
                    label { "Placement"
                        select { value: placement_choice(), onchange: move |e| { placement_choice.set(e.value()); request_id.set(RequestId::new()); },
                            option { value: "any", "Any eligible orchestrator ({active_machines.len()})" }
                            for m in &active_machines {
                                option { key: "{m.id}", value: "machine:{m.id}", "Orchestrator: {m.id}" }
                            }
                            for s in &storage_ids {
                                option { key: "st-{s}", value: "storage:{s}", "Shared storage: {s}" }
                            }
                        }
                    }
                    if !error().is_empty() {
                        p { class: "error", role: "alert", "{error}" }
                    }
                    div { class: "workspace-clone-actions",
                        button { r#type: "submit", class: "primary", disabled: busy() || active_machines.is_empty(), "Clone and select" }
                        button { r#type: "button", disabled: busy(), onclick: move |_| oncancel.call(()), "Back" }
                    }
                },
            }
        }
    }
}
