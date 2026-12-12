use dioxus::prelude::*;
use gatehouse_webui_api::{
    ApiError, Client, ForkCheckpoint, Machine, RestoreScope, TurnCheckpoint, WorkerTemplate,
    format_template_option, format_template_summary, runtime_backend_label,
};
use gatehouse_wire::{CommandId, SessionId};
use mochiba_webui_provider_workbench::WorkerTarget;

#[component]
pub fn ForkForm(
    client: Client,
    checkpoint: TurnCheckpoint,
    is_revert: bool,
    oncancel: EventHandler<()>,
) -> Element {
    let mut target = use_signal(|| None::<WorkerTarget>);
    let mut path = use_signal(String::new);
    let mut tree = use_signal(String::new);
    let mut files = use_signal(|| false);
    let mut busy = use_signal(|| false);
    let mut error = use_signal(String::new);
    let mut ids = use_signal(|| (SessionId::new(), CommandId::new()));
    let setup = client.clone();
    let data = use_resource(move || {
        let api = setup.clone();
        async move {
            let session = api.session(checkpoint.session_id).await?.value;
            let machines = api
                .catalog_all::<Machine>("machines")
                .await?
                .into_iter()
                .map(|row| row.value)
                .filter(|m| {
                    m.profile_id == session.start.request.profile_id
                        && !m.is_revoked
                        && !m.is_draining
                })
                .collect::<Vec<_>>();
            let managed = session.start.request.execution.is_worker_identity();
            let templates = api
                .worker_templates()
                .await?
                .into_iter()
                .filter(|row| row.profile_id == session.start.request.profile_id)
                .collect::<Vec<_>>();
            let head = api.conversation(checkpoint.session_id).await?;
            let current = api.session(head.active_session_id).await?.value;
            Ok::<_, ApiError>((
                head.id,
                head.active_session_id,
                current.last_sequence,
                machines,
                templates,
                managed,
                session.owner_id,
                session.start.request.profile_id,
            ))
        }
    });
    let read = data.read();
    let Some(result) = read.as_ref() else {
        return rsx! { p { role: "status", "Loading orchestrators…" } };
    };
    let (_root, active, sequence, machines, templates, managed, owner, profile) = match result {
        Ok(result) => result,
        Err(e) => return rsx! { p { role: "alert", "Could not load orchestrators. {e}" } },
    };
    let (active_sequence, active) = (*sequence, *active);
    let managed = *managed;
    let tree_client = client.clone();
    let can_choose_tree = managed && !matches!(target(), Some(WorkerTarget::OnDemand(_)));
    let selected_template = match target() {
        Some(WorkerTarget::OnDemand(id)) => templates.iter().find(|row| row.id == id),
        _ => None,
    };
    rsx! {
        form {
            class: "checkpoint-form",
            onsubmit: move |e| {
                e.prevent_default();
                let Some(worker) = target() else {
                    return;
                };
                if busy() {
                    return;
                }
                busy.set(true);
                error.set(String::new());
                let client = client.clone();
                spawn(async move {
                    let (destination, launch_id) = ids();
                    let machine_id = match worker.ready(&client, destination).await {
                        Ok(machine) => machine,
                        Err(failure) => {
                            error.set(format!("Could not prepare this orchestrator. {failure}"));
                            busy.set(false);
                            return;
                        }
                    };
                    let request = ForkCheckpoint {
                        destination,
                        is_review: false,
                        launch_id,
                        machine_id,
                        scope: if files() {
                            RestoreScope::ConversationAndFiles
                        } else {
                            RestoreScope::Conversation
                        },
                        workspace_id: (!tree().is_empty()).then(&*tree),
                        workspace_path: (!managed).then(&*path),
                        target: None,
                    };
                    let result = if is_revert {
                        client
                            .revert_thread(
                                checkpoint,
                                &gatehouse_webui_api::RevertThread {
                                    expected_active: active,
                                    expected_sequence: active_sequence,
                                    replacement: request,
                                },
                            )
                            .await
                            .map(|head| head.id)
                    } else {
                        client
                            .fork_checkpoint(checkpoint, &request)
                            .await
                            .map(|_| destination)
                    };
                    match result {
                        Ok(id) => {
                            if let Some(w) = web_sys::window() {
                                let _ = w.location().assign(&format!("/sessions/{id}"));
                            }
                        }
                        Err(e) => error.set(format!("Could not update this thread. {e}")),
                    }
                    busy.set(false);
                });
            },
            label {
                "Orchestrator"
                select {
                    required: true,
                    disabled: busy(),
                    onchange: move |e| {
                        let value = e.value();
                        target.set(
                            value
                                .strip_prefix("machine/")
                                .map(|id| WorkerTarget::Registered(id.into()))
                                .or_else(|| {
                                    value
                                        .strip_prefix("template/")
                                        .map(|id| WorkerTarget::OnDemand(id.into()))
                                }),
                        );
                        ids.set((SessionId::new(), CommandId::new()));
                        tree.set(String::new());
                    },
                    option { value: "", "Choose an orchestrator" }
                    for row in machines {
                        option { value: "machine/{row.id}", {format_machine_option(row)} }
                    }
                    for row in templates {
                        option { value: "template/{row.id}", {format_template_choice(row)} }
                    }
                }
            }
            if let Some(template) = selected_template {
                small { {format_template_summary(template)} }
            }
            if can_choose_tree {
                crate::delegation::WorktreePicker {
                    client: tree_client.clone(),
                    profile: *profile,
                    owner: *owner,
                    selected: tree,
                }
            }
            if !managed {
                label {
                    "Separate workspace directory"
                    input {
                        required: true,
                        value: path,
                        disabled: busy(),
                        oninput: move |e| path.set(e.value()),
                    }
                }
            }
            if checkpoint.has_workspace_changeset && managed {
                label {
                    input {
                        r#type: "checkbox",
                        checked: files(),
                        disabled: busy(),
                        onchange: move |e| files.set(e.checked()),
                    }
                    "Include workspace files"
                }
            }
            if is_revert {
                small { "The thread returns to this turn. Queued follow-ups continue on the replacement orchestrator." }
            } else {
                small { "The new thread inherits this turn’s history, profile and approval policy." }
            }
            div { class: "toolbar",
                button {
                    r#type: "submit",
                    disabled: busy() || target().is_none(),
                    if busy() {
                        "Starting orchestrator…"
                    } else if is_revert {
                        "Revert this thread"
                    } else {
                        "Create fork"
                    }
                }
                button {
                    r#type: "button",
                    disabled: busy(),
                    onclick: move |_| oncancel.call(()),
                    "Cancel"
                }
            }
            if !error().is_empty() {
                p { class: "error", role: "alert", "{error}" }
            }
        }
    }
}

fn format_machine_option(machine: &Machine) -> String {
    match machine.runtime_backend {
        Some(runtime) => format!("{} · {}", machine.id, runtime_backend_label(runtime)),
        None => machine.id.clone(),
    }
}

pub(crate) fn format_template_choice(template: &WorkerTemplate) -> String {
    let base = format_template_option(template);
    if template.runtime_backend.is_some() {
        format!("{base} · on demand")
    } else {
        base
    }
}
