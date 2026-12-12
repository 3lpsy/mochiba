use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, FilesystemEntry, FilesystemOperation, FilesystemResponse, SessionId,
};

fn is_single_name(value: &str) -> bool {
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\'])
}

fn child_path(directory: &str, name: &str) -> String {
    if directory.is_empty() {
        name.to_owned()
    } else {
        format!("{directory}/{name}")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryMode {
    Idle,
    Rename,
    Delete,
}

#[component]
#[allow(clippy::too_many_lines)]
pub(super) fn EntryActions(
    client: Client,
    actor: ActorId,
    session: SessionId,
    directory: String,
    entry: FilesystemEntry,
    is_rename_supported: bool,
    is_delete_supported: bool,
    onrenamed: EventHandler<(String, String)>,
    ondeleted: EventHandler<String>,
    onerror: EventHandler<String>,
) -> Element {
    let mut mode = use_signal(|| EntryMode::Idle);
    let mut rename_value = use_signal(|| entry.name.clone());
    let mut busy = use_signal(|| false);
    let source = child_path(&directory, &entry.name);
    let version = entry.version.clone();
    rsx! {
        div { class: "file-entry-actions",
            if mode() == EntryMode::Idle {
                if is_rename_supported {
                    button {
                        class: "file-entry-action",
                        disabled: busy(),
                        aria_label: "Rename {entry.name}",
                        onclick: {
                            let current = entry.name.clone();
                            move |_| {
                                rename_value.set(current.clone());
                                mode.set(EntryMode::Rename);
                                onerror.call(String::new());
                            }
                        },
                        "Rename"
                    }
                }
                if is_delete_supported {
                    button {
                        class: "file-entry-action danger",
                        disabled: busy(),
                        aria_label: "Delete {entry.name}",
                        onclick: move |_| {
                            mode.set(EntryMode::Delete);
                            onerror.call(String::new());
                        },
                        "Delete"
                    }
                }
            }
            if mode() == EntryMode::Rename {
                form {
                    class: "file-entry-inline-form",
                    onsubmit: {
                        let api = client.clone();
                        let directory = directory.clone();
                        let source = source.clone();
                        let expected_version = version.clone();
                        let original = entry.name.clone();
                        move |event| {
                            event.prevent_default();
                            if busy() {
                                return;
                            }
                            let next = rename_value();
                            if !is_single_name(&next) || next == original {
                                onerror.call("Enter a different valid name without directory separators.".into());
                                return;
                            }
                            let destination = child_path(&directory, &next);
                            let api = api.clone();
                            let source = source.clone();
                            let expected_version = expected_version.clone();
                            busy.set(true);
                            spawn(async move {
                                match mochiba_webui_provider_workbench::fs::request(
                                    &api,
                                    actor,
                                    session,
                                    source.clone(),
                                    FilesystemOperation::Rename {
                                        destination: destination.clone(),
                                        expected_version,
                                    },
                                )
                                .await
                                {
                                    Ok(FilesystemResponse::Renamed { .. }) => {
                                        mode.set(EntryMode::Idle);
                                        onerror.call(String::new());
                                        onrenamed.call((source, destination));
                                    }
                                    Ok(_) => onerror.call("Unexpected rename response.".into()),
                                    Err(failure) => onerror.call(failure),
                                }
                                busy.set(false);
                            });
                        }
                    },
                    input {
                        aria_label: "Rename {entry.name}",
                        required: true,
                        maxlength: 255,
                        value: rename_value(),
                        oninput: move |event| rename_value.set(event.value()),
                    }
                    button { class: "primary", r#type: "submit", disabled: busy(), "Save" }
                    button {
                        r#type: "button",
                        disabled: busy(),
                        onclick: move |_| mode.set(EntryMode::Idle),
                        "Cancel"
                    }
                }
            }
            if mode() == EntryMode::Delete {
                div { class: "file-entry-confirm", role: "alert",
                    span { "Delete {entry.name}?" }
                    button {
                        class: "danger",
                        disabled: busy(),
                        onclick: {
                            let api = client.clone();
                            let source = source.clone();
                            let expected_version = version.clone();
                            move |_| {
                                if busy() {
                                    return;
                                }
                                let api = api.clone();
                                let source = source.clone();
                                let expected_version = expected_version.clone();
                                busy.set(true);
                                spawn(async move {
                                    match mochiba_webui_provider_workbench::fs::request(
                                        &api,
                                        actor,
                                        session,
                                        source.clone(),
                                        FilesystemOperation::Delete { expected_version },
                                    )
                                    .await
                                    {
                                        Ok(FilesystemResponse::Deleted) => {
                                            mode.set(EntryMode::Idle);
                                            onerror.call(String::new());
                                            ondeleted.call(source);
                                        }
                                        Ok(_) => onerror.call("Unexpected delete response.".into()),
                                        Err(failure) => onerror.call(failure),
                                    }
                                    busy.set(false);
                                });
                            }
                        },
                        "Confirm delete"
                    }
                    button {
                        disabled: busy(),
                        onclick: move |_| mode.set(EntryMode::Idle),
                        "Cancel"
                    }
                }
            }
        }
    }
}
