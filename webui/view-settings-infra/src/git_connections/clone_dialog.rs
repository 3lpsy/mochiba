use dioxus::prelude::*;
use gatehouse_webui_api::{ApiError, Client, Machine, workspace::Durability};
use gatehouse_wire::{GitConnectionRecord, RequestId};
use gatehouse_workspace::{AcquisitionRoute, CloneWorkspaceRequest};

use super::model::{eligible_machines, placement_for_choice};

#[component]
pub fn CloneDialog(
    client: Client,
    connection: GitConnectionRecord,
    machines: Vec<Machine>,
    oncloned: EventHandler<String>,
    onclose: EventHandler<()>,
) -> Element {
    let mut branch = use_signal(|| "main".to_owned());
    let mut label = use_signal(|| connection.label.clone());
    let mut durability = use_signal(|| "persistent".to_owned());
    let mut placement_choice = use_signal(|| "any".to_owned());
    let mut request_id = use_signal(RequestId::new);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);

    let active_machines = eligible_machines(&machines, connection.profile);
    let mut storage_ids = std::collections::BTreeSet::new();
    for m in &active_machines {
        for s in &m.shared_storage_ids {
            storage_ids.insert(s.clone());
        }
    }

    let submit_client = client.clone();
    let submit_machines = machines.clone();
    let submit_conn = connection.clone();
    let on_submit = move |event: FormEvent| {
        event.prevent_default();
        if busy() {
            return;
        }
        let branch_val = branch().trim().to_owned();
        if branch_val.is_empty() {
            error.set("Enter a branch or ref to clone.".into());
            return;
        }
        let placement = match placement_for_choice(
            &placement_choice(),
            &submit_machines,
            submit_conn.profile,
        ) {
            Ok(p) => p,
            Err(msg) => {
                error.set(msg);
                return;
            }
        };
        let dur = if durability() == "scratch" {
            Durability::Scratch
        } else {
            Durability::Persistent
        };
        let label_opt = {
            let trimmed = label().trim().to_owned();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        let req = CloneWorkspaceRequest {
            request_id: request_id(),
            connection_id: submit_conn.id.clone(),
            branch: branch_val,
            label: label_opt,
            profile_id: submit_conn.profile,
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
        div { class: "git-clone-panel", role: "region", aria_label: "Clone repository",
            div { class: "git-clone-header",
                div {
                    h3 { "Clone {connection.label}" }
                    p { class: "muted git-mono", "{connection.repository}" }
                }
                button { r#type: "button", disabled: busy(), onclick: move |_| onclose.call(()), "Close" }
            }
            form { class: "settings-form git-clone-form", onsubmit: on_submit,
                label { "Branch"
                    input { required: true, value: branch(), oninput: move |e| { branch.set(e.value()); request_id.set(RequestId::new()); } }
                }
                label { "Workspace label"
                    input { maxlength: 128, value: label(), placeholder: "{connection.label}", oninput: move |e| { label.set(e.value()); request_id.set(RequestId::new()); } }
                }
                label { "Durability"
                    select { value: durability(), onchange: move |e| { durability.set(e.value()); request_id.set(RequestId::new()); },
                        option { value: "persistent", "Persistent (kept across sessions)" }
                        option { value: "scratch", "Scratch (temporary)" }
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
                    p { class: "full error", role: "alert", "{error}" }
                }
                div { class: "full settings-actions",
                    button { r#type: "submit", class: "primary", disabled: busy() || active_machines.is_empty(), "Clone workspace" }
                    button { r#type: "button", disabled: busy(), onclick: move |_| onclose.call(()), "Cancel" }
                }
            }
        }
    }
}
