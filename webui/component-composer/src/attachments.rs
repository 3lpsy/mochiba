//! DOM file picker, drag-drop, and clipboard intake for the composer (zero WASM heap copy).

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_webui_model::DraftAttachment;
use gatehouse_wire::{RequestId, SessionId};
use mochiba_webui_component_attachments::AttachmentHandles;
use mochiba_webui_component_icons::{Glyph, Icon};
use wasm_bindgen::JsCast;

/// Adds files dropped onto the composer card when input is enabled.
pub(crate) fn handle_drop(
    event: &Event<DragData>,
    is_disabled: bool,
    client: &Client,
    session: Option<SessionId>,
    attachments: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
    error: Signal<String>,
) {
    event.prevent_default();
    if is_disabled {
        return;
    }
    if let Some(drag) = event.data().downcast::<web_sys::DragEvent>()
        && let Some(files) = drag.data_transfer().and_then(|data| data.files())
    {
        mochiba_webui_component_attachments::add_browser_files(
            &files,
            client,
            session,
            attachments,
            handles,
            error,
        );
    }
}

/// Captures pasted files or >32 KiB pasted text into composer attachments.
pub(crate) fn handle_paste(
    event: &Event<ClipboardData>,
    is_disabled: bool,
    client: &Client,
    session: Option<SessionId>,
    attachments: Signal<Vec<DraftAttachment>>,
    handles: &AttachmentHandles,
    error: Signal<String>,
) {
    if is_disabled {
        return;
    }
    if let Some(clipboard) = event
        .data()
        .downcast::<web_sys::Event>()
        .and_then(|raw| raw.dyn_ref::<web_sys::ClipboardEvent>())
        && let Some(data) = clipboard.clipboard_data()
    {
        let files = mochiba_webui_component_attachments::clipboard_files(&data);
        if !files.is_empty() {
            event.prevent_default();
            mochiba_webui_component_attachments::add_browser_selection(
                files,
                client,
                session,
                attachments,
                handles,
                error,
            );
        } else if mochiba_webui_component_attachments::add_large_paste(
            &data,
            client,
            session,
            attachments,
            handles,
            error,
        ) {
            event.prevent_default();
        }
    }
}

#[component]
pub(crate) fn AttachFiles(
    client: Client,
    session: Option<SessionId>,
    attachments: Signal<Vec<DraftAttachment>>,
    handles: AttachmentHandles,
    error: Signal<String>,
    busy: Signal<bool>,
) -> Element {
    let input_id = use_signal(|| format!("composer-attach-{}", RequestId::new()));
    rsx! {
        label { class: "attach-control", title: "Attach, paste, or drop files (up to 100 files, 50 MiB each)",
            Icon { kind: Glyph::Attach }
            span { class: "visually-hidden", "Attach files" }
            input {
                id: "{input_id}",
                r#type: "file",
                aria_label: "Attach files",
                multiple: true,
                disabled: busy(),
                onchange: move |_| {
                    // Read DOM File handles directly without copying 50 MiB into WASM memory.
                    if let Some(input) = web_sys::window()
                        .and_then(|w| w.document())
                        .and_then(|d| d.get_element_by_id(&input_id()))
                        .and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok())
                    {
                        mochiba_webui_component_attachments::add_input_files(
                            &input,
                            &client,
                            session,
                            attachments,
                            &handles,
                            error,
                        );
                    }
                },
            }
        }
    }
}
