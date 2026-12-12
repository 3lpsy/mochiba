use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{
    ActorId, FilesystemEntry, FilesystemOperation, FilesystemResponse, RequestId, SessionId,
};

pub(super) async fn load_directory(
    client: &Client,
    actor: ActorId,
    session: SessionId,
    path: &str,
) -> Result<Vec<FilesystemEntry>, String> {
    let mut entries = Vec::new();
    let mut after = None;
    for _ in 0..100 {
        let prior = after.clone();
        match mochiba_webui_provider_workbench::fs::request(
            client,
            actor,
            session,
            path.to_owned(),
            FilesystemOperation::List { after, limit: 256 },
        )
        .await?
        {
            FilesystemResponse::List {
                entries: page,
                next,
            } => {
                entries.extend(page);
                if next.is_some() && next <= prior {
                    return Err("Invalid directory cursor".into());
                }
                if entries.len() > 10_000 {
                    return Err("Directory exceeds the browser listing limit.".into());
                }
                after = next;
                if after.is_none() {
                    return Ok(entries);
                }
            }
            _ => return Err("Unexpected file listing response".into()),
        }
    }
    Err("Directory exceeds the browser listing limit.".into())
}

#[component]
#[allow(clippy::too_many_lines)]
pub(super) fn EntryList(
    client: Client,
    actor: ActorId,
    session: SessionId,
    entries: Vec<FilesystemEntry>,
    path: Signal<String>,
    preview_request: Signal<RequestId>,
    error: Signal<String>,
    can_write: bool,
    can_rename: bool,
    can_delete: bool,
    onopen: EventHandler<mochiba_webui_provider_workbench::Document>,
    onrenamed: EventHandler<(String, String)>,
    ondeleted: EventHandler<String>,
) -> Element {
    let file_drafts = try_use_context::<Signal<mochiba_webui_provider_workbench::FileDraftStore>>();
    let current_dir = path();
    rsx! {
        ul { class: "file-list",
            for entry in &entries {
                {
                    let child_path = if current_dir.is_empty() {
                        entry.name.clone()
                    } else {
                        format!("{current_dir}/{}", entry.name)
                    };
                    let has_unsaved_draft = !entry.is_directory
                        && file_drafts
                            .is_some_and(|store| store.read().is_dirty(session, &child_path));
                    rsx! {
                        li { key: "{entry.name}",
                            button {
                                class: if entry.is_directory { "is-dir" } else { "" },
                                onclick: {
                                    let entry = entry.clone();
                                    let client = client.clone();
                                    move |_| {
                                        let child = if path().is_empty() {
                                            entry.name.clone()
                                        } else {
                                            format!("{}/{}", path(), entry.name)
                                        };
                                        let request_id = RequestId::new();
                                        preview_request.set(request_id);
                                        error.set(String::new());
                                        if entry.is_directory {
                                            path.set(child);
                                        } else {
                                            let client = client.clone();
                                            let known_size = Some(entry.size);
                                            spawn(async move {
                                                let result = crate::open::open_workspace_file(
                                                    &client,
                                                    actor,
                                                    session,
                                                    child,
                                                    known_size,
                                                    can_write,
                                                )
                                                .await;
                                                if preview_request() != request_id {
                                                    return;
                                                }
                                                match result {
                                                    Ok(document) => onopen.call(document),
                                                    Err(failure) => error.set(failure),
                                                }
                                            });
                                        }
                                    }
                                },
                                mochiba_webui_component_icons::Icon {
                                    kind: if entry.is_directory {
                                        mochiba_webui_component_icons::Glyph::Folder
                                    } else {
                                        mochiba_webui_component_icons::Glyph::File
                                    },
                                    size: 15,
                                }
                                "{entry.name}"
                                if has_unsaved_draft {
                                    span { class: "editor-dirty-badge file-list-dirty", "Unsaved" }
                                }
                            }
                            if can_rename || can_delete {
                                crate::actions::EntryActions {
                                    client: client.clone(),
                                    actor,
                                    session,
                                    directory: path(),
                                    entry: entry.clone(),
                                    is_rename_supported: can_rename,
                                    is_delete_supported: can_delete,
                                    onrenamed,
                                    ondeleted,
                                    onerror: move |message| error.set(message),
                                }
                            }
                        }
                    }
                }
            }
            if entries.is_empty() {
                li { class: "empty-small", "Empty directory" }
            }
        }
    }
}
