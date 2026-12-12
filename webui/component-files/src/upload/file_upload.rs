//! Workspace file upload control with drag-and-drop, progress bar, and cancel support.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use dioxus::prelude::*;
use gatehouse_webui_api::Client;
use gatehouse_wire::{ActorId, RequestId, SessionId};
use mochiba_webui_component_media::format_bytes;
use wasm_bindgen::JsCast;

#[derive(Clone, PartialEq, Eq)]
struct PendingUploadMeta {
    path: String,
    size: u64,
}

#[component]
#[allow(clippy::too_many_lines)]
pub(crate) fn Upload(
    client: Client,
    actor: ActorId,
    session: SessionId,
    path: String,
    is_chunked_upload_supported: bool,
    max_upload_bytes: u64,
    ondone: EventHandler<()>,
) -> Element {
    let effective_limit = if is_chunked_upload_supported && max_upload_bytes > 0 {
        max_upload_bytes
    } else {
        65_536
    };
    let input_id = use_signal(|| format!("ws-upload-{}", RequestId::new()));
    let selected_file = use_hook(|| Rc::new(RefCell::new(None::<web_sys::File>)));
    let cancel_slot = use_hook(|| Rc::new(RefCell::new(None::<Rc<Cell<bool>>>)));
    let mut meta = use_signal(|| None::<PendingUploadMeta>);
    let mut busy = use_signal(|| false);
    let mut phase = use_signal(String::new);
    let mut progress_sent = use_signal(|| 0_u64);
    let mut progress_total = use_signal(|| 0_u64);
    let mut error = use_signal(String::new);
    let mut is_drag_over = use_signal(|| false);

    let accept_slot = selected_file.clone();
    let base_path = path.clone();
    let mut accept_browser_file = move |chosen: web_sys::File| {
        let name = chosen.name();
        if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\\', '\0']) {
            error.set("Invalid filename.".into());
            return;
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let size = chosen.size().max(0.0) as u64;
        if size > effective_limit {
            error.set(format!(
                "Choose a file no larger than {}.",
                format_bytes(effective_limit)
            ));
            return;
        }
        let target = if base_path.is_empty() {
            name
        } else {
            format!("{base_path}/{name}")
        };
        *accept_slot.borrow_mut() = Some(chosen);
        meta.set(Some(PendingUploadMeta { path: target, size }));
        error.set(String::new());
    };

    let mut drop_accept = accept_browser_file.clone();
    let upload_slot = selected_file.clone();
    let upload_cancel = cancel_slot.clone();
    let clear_slot = selected_file.clone();
    let pct = if progress_total() > 0 {
        u8::try_from(
            progress_sent()
                .saturating_mul(100)
                .checked_div(progress_total())
                .unwrap_or(0)
                .min(100),
        )
        .unwrap_or(100)
    } else {
        0
    };

    rsx! {
        div {
            class: if is_drag_over() { "file-upload drop-active" } else { "file-upload" },
            ondragenter: move |e| { e.prevent_default(); is_drag_over.set(true); },
            ondragover: move |e| { e.prevent_default(); is_drag_over.set(true); },
            ondragleave: move |_| is_drag_over.set(false),
            ondrop: move |e| {
                e.prevent_default();
                is_drag_over.set(false);
                if busy() {
                    return;
                }
                if let Some(drag) = e.data().downcast::<web_sys::DragEvent>()
                    && let Some(chosen) = drag.data_transfer().and_then(|d| d.files()).and_then(|f| f.get(0))
                {
                    drop_accept(chosen);
                }
            },
            label { class: "attach-control",
                "Upload a new file"
                input {
                    id: "{input_id}",
                    r#type: "file",
                    disabled: busy(),
                    onchange: move |_| {
                        // Read DOM File directly (no 50 MiB read_bytes copy into WASM memory).
                        if let Some(input) = web_sys::window()
                            .and_then(|w| w.document())
                            .and_then(|d| d.get_element_by_id(&input_id()))
                            .and_then(|el| el.dyn_into::<web_sys::HtmlInputElement>().ok())
                        {
                            if let Some(chosen) = input.files().and_then(|f| f.get(0)) {
                                accept_browser_file(chosen);
                            }
                            input.set_value("");
                        }
                    },
                }
            }
            if let Some(selected) = meta() {
                p { class: "file-upload-selected", "{selected.path} · {format_bytes(selected.size)}" }
                if busy() {
                    div { class: "attachment-progress", role: "progressbar", aria_valuenow: "{pct}", aria_valuemin: "0", aria_valuemax: "100",
                        div { class: "attachment-progress-fill", style: "width: {pct}%;" }
                    }
                    p { class: "muted", "{phase()} {format_bytes(progress_sent())} / {format_bytes(progress_total())}" }
                }
                div { class: "file-upload-actions",
                    button {
                        class: "primary",
                        disabled: busy(),
                        onclick: move |_| {
                            if busy() {
                                return;
                            }
                            let Some(selected_meta) = meta() else { return; };
                            let Some(file_handle) = upload_slot.borrow().clone() else {
                                error.set("Re-select the file to upload.".into());
                                return;
                            };
                            let api = client.clone();
                            let flag = Rc::new(Cell::new(false));
                            *upload_cancel.borrow_mut() = Some(flag.clone());
                            let slot_done = upload_slot.clone();
                            let cancel_done = upload_cancel.clone();
                            busy.set(true);
                            phase.set("Starting...".into());
                            progress_sent.set(0);
                            progress_total.set(selected_meta.size);
                            error.set(String::new());
                            spawn(async move {
                                let res = crate::chunked_upload::upload_browser_file(
                                    &api,
                                    actor,
                                    session,
                                    selected_meta.path,
                                    file_handle,
                                    selected_meta.size,
                                    is_chunked_upload_supported,
                                    flag,
                                    |label, sent, total| {
                                        phase.set(label.to_owned());
                                        progress_sent.set(sent);
                                        progress_total.set(total);
                                    },
                                )
                                .await;
                                *cancel_done.borrow_mut() = None;
                                match res {
                                    Ok(()) => {
                                        *slot_done.borrow_mut() = None;
                                        meta.set(None);
                                        error.set("File uploaded.".into());
                                        ondone.call(());
                                    }
                                    Err(failure) => error.set(failure),
                                }
                                busy.set(false);
                            });
                        },
                        if busy() { "Uploading..." } else { "Upload file" }
                    }
                    if busy() {
                        button {
                            r#type: "button",
                            onclick: move |_| {
                                if let Some(flag) = cancel_slot.borrow().as_ref() {
                                    flag.set(true);
                                }
                            },
                            "Cancel"
                        }
                    } else {
                        button {
                            r#type: "button",
                            onclick: move |_| {
                                *clear_slot.borrow_mut() = None;
                                meta.set(None);
                                error.set(String::new());
                            },
                            "Remove"
                        }
                    }
                }
            }
            small { "Creates a new file up to {format_bytes(effective_limit)}. Existing files are never overwritten." }
            if !error().is_empty() { p { role: "status", "{error}" } }
        }
    }
}
