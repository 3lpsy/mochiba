use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, FilesystemOperation, FilesystemResponse, RequestId, SessionId};

#[derive(Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)]
struct FileCapabilities {
    is_create_supported: bool,
    is_write_supported: bool,
    is_mkdir_supported: bool,
    is_rename_supported: bool,
    is_delete_supported: bool,
    is_session_stopped: bool,
    is_chunked_upload_supported: bool,
    max_upload_bytes: u64,
}

#[component]
#[allow(clippy::too_many_lines)]
pub(crate) fn Files(
    client: Client,
    actor: ActorId,
    session: SessionId,
    is_runtime_available: bool,
    onopen: EventHandler<mochiba_webui_provider_workbench::Document>,
    onrenamed: EventHandler<(String, String)>,
    ondeleted: EventHandler<String>,
) -> Element {
    let mut state = use_context::<Signal<mochiba_webui_provider_workbench::Workspaces>>();
    let mut path = use_signal(move || {
        state
            .read()
            .0
            .get(&session)
            .map(|workspace| workspace.directory.clone())
            .unwrap_or_default()
    });
    use_effect(move || state.write().0.entry(session).or_default().directory = path());
    let mut revision = use_signal(|| 0_u32);
    let error = use_signal(String::new);
    let mut preview_request = use_signal(RequestId::new);
    let capability_client = client.clone();
    let mut capabilities = use_resource(move || {
        let _ = is_runtime_available;
        let client = capability_client.clone();
        async move {
            match mochiba_webui_provider_workbench::fs::request(
                &client,
                actor,
                session,
                String::new(),
                FilesystemOperation::Capabilities,
            )
            .await?
            {
                FilesystemResponse::Capabilities {
                    is_create_supported,
                    is_write_supported,
                    is_mkdir_supported,
                    is_rename_supported,
                    is_delete_supported,
                    is_session_stopped,
                    is_chunked_upload_supported,
                    max_upload_bytes,
                    ..
                } => Ok::<_, String>(FileCapabilities {
                    is_create_supported,
                    is_write_supported,
                    is_mkdir_supported,
                    is_rename_supported,
                    is_delete_supported,
                    is_session_stopped,
                    is_chunked_upload_supported,
                    max_upload_bytes,
                }),
                _ => Err("Unexpected filesystem capability response.".into()),
            }
        }
    });
    let list_client = client.clone();
    let listing = use_resource(move || {
        let _ = is_runtime_available;
        let _ = revision();
        let path = path();
        let client = list_client.clone();
        async move { crate::listing::load_directory(&client, actor, session, &path).await }
    });
    let caps = capabilities
        .read()
        .as_ref()
        .and_then(|result| result.as_ref().ok().copied());
    let is_read_only = !is_runtime_available || caps.is_some_and(|value| value.is_session_stopped);
    let can_rename = !is_read_only && caps.is_some_and(|value| value.is_rename_supported);
    let can_delete = !is_read_only && caps.is_some_and(|value| value.is_delete_supported);
    let can_write = !is_read_only && caps.is_some_and(|value| value.is_write_supported);
    rsx! {
        section { class: "files",
            div { class: "files-header",
                div { class: "toolbar",
                    button {
                        disabled: path().is_empty(),
                        onclick: move |_| {
                            let current = path();
                            path.set(
                                current
                                    .rsplit_once('/')
                                    .map_or(String::new(), |(parent, _)| parent.into()),
                            );
                            preview_request.set(RequestId::new());
                        },
                        "↑ Up"
                    }
                    button {
                        onclick: move |_| revision += 1,
                        mochiba_webui_component_icons::Icon {
                            kind: mochiba_webui_component_icons::Glyph::Refresh,
                            size: 14,
                        }
                        "Refresh"
                    }
                }
            }
            p { class: "file-path", "/{path}" }
            match capabilities.read().as_ref() {
                None => rsx! { p { class: "muted", "Checking file access…" } },
                Some(Ok(value)) if value.is_session_stopped || !is_runtime_available => rsx! {
                    p { class: "muted", "Read-only view of retained session workspace." }
                },
                Some(Ok(value)) if value.is_create_supported || value.is_mkdir_supported => rsx! {
                    div { class: "files-actions-row",
                        if value.is_create_supported {
                            crate::upload::NewFile {
                                client: client.clone(),
                                actor,
                                session,
                                path: path(),
                                ondone: move |()| revision += 1,
                            }
                        }
                        if value.is_mkdir_supported {
                            crate::upload::NewFolder {
                                client: client.clone(),
                                actor,
                                session,
                                path: path(),
                                ondone: move |()| revision += 1,
                            }
                        }
                        if value.is_create_supported {
                            crate::upload::Upload {
                                client: client.clone(),
                                actor,
                                session,
                                path: path(),
                                is_chunked_upload_supported: value.is_chunked_upload_supported,
                                max_upload_bytes: value.max_upload_bytes,
                                ondone: move |()| revision += 1,
                            }
                        }
                    }
                },
                Some(Ok(_)) => rsx! {
                    p { class: "muted", "File uploads are unavailable for this runtime." }
                },
                Some(Err(failure)) => rsx! {
                    p { class: "error", role: "alert", "Could not check file access: {failure}" }
                    button { onclick: move |_| capabilities.restart(), "Retry capability check" }
                },
            }
            match listing.read().as_ref() {
                None => rsx! { p { class: "muted", "Loading files…" } },
                Some(Err(e)) => rsx! { p { class: "error", role: "alert", "{e}" } },
                Some(Ok(entries)) => rsx! {
                    crate::listing::EntryList {
                        client: client.clone(),
                        actor,
                        session,
                        entries: entries.clone(),
                        path,
                        preview_request,
                        error,
                        can_write,
                        can_rename,
                        can_delete,
                        onopen,
                        onrenamed: move |(old, new)| {
                            onrenamed.call((old, new));
                            revision += 1;
                        },
                        ondeleted: move |removed| {
                            ondeleted.call(removed);
                            revision += 1;
                        },
                    }
                },
            }
            if !error().is_empty() {
                p { class: "error", role: "alert", "{error}" }
            }
        }
    }
}
