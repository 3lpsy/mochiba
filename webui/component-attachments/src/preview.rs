//! Composer attachment tray with N/100 badge, Clear all, real progress bars, Retry, Remove, and preview modal.

use dioxus::prelude::*;
use gatehouse_webui_api::{Client, attachment_download_url};
use gatehouse_webui_model::{AttachmentUploadState, DraftAttachment};
use gatehouse_wire::{MAX_MESSAGE_ATTACHMENTS, SessionId};
use mochiba_webui_component_media::{MediaKind, format_bytes};

use crate::handles::AttachmentHandles;
use crate::upload::{clear_all_attachments, remove_attachment, retry_attachment};

const MAX_TEXT_PREVIEW_BYTES: usize = 256 * 1024;

/// True when an attachment can be previewed as bounded UTF-8 text in the composer lightbox.
fn is_text_previewable(item: &DraftAttachment, media: MediaKind) -> bool {
    !media.is_binary_stream()
        || item
            .mime
            .split(';')
            .next()
            .map(str::trim)
            .is_some_and(|mime| mime.to_ascii_lowercase().starts_with("text/"))
}

/// Reads up to `MAX_TEXT_PREVIEW_BYTES` of UTF-8 text from a browser `Blob` handle.
#[allow(clippy::cast_precision_loss)]
async fn read_blob_text_preview(blob: &web_sys::Blob) -> Option<String> {
    let slice = blob
        .slice_with_f64_and_f64(0.0, MAX_TEXT_PREVIEW_BYTES as f64)
        .ok()?;
    let buf = wasm_bindgen_futures::JsFuture::from(slice.array_buffer())
        .await
        .ok()?;
    let bytes = js_sys::Uint8Array::new(&buf).to_vec();
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[component]
pub fn Previews(
    client: Client,
    session: Option<SessionId>,
    items: Signal<Vec<DraftAttachment>>,
    handles: AttachmentHandles,
) -> Element {
    let mut preview = use_signal(|| None::<DraftAttachment>);
    let mut preview_text = use_signal(|| None::<String>);
    let list = items();
    if list.is_empty() {
        return rsx! {};
    }

    let total = list.len();
    let uploading = list.iter().filter(|i| i.is_uploading()).count();
    let failed = list.iter().filter(|i| i.is_failed()).count();
    let clear_client = client.clone();
    let clear_handles = handles.clone();

    rsx! {
        div { class: "attachments-tray",
            div { class: "attachments-tray-bar",
                span { class: "attachments-count-badge", "{total} / {MAX_MESSAGE_ATTACHMENTS}" }
                if uploading > 0 {
                    span { class: "attachments-status uploading", role: "status", "Uploading {uploading}..." }
                } else if failed > 0 {
                    span { class: "attachments-status failed", role: "alert", "{failed} failed" }
                } else if session.is_none() {
                    span { class: "attachments-status", "Uploads on send" }
                }
                button {
                    r#type: "button",
                    class: "attachments-clear-btn",
                    onclick: move |_| {
                        clear_all_attachments(clear_client.clone(), session, items, &clear_handles);
                    },
                    "Clear all"
                }
            }
            div { class: "attachments",
                for item in list {
                    {
                        let item_id = item.id;
                        let media = MediaKind::from_attachment_kind(item.kind);
                        let thumb_url = if media.is_image_like() {
                            handles.object_url(item_id).or_else(|| {
                                match (&item.state, session) {
                                    (AttachmentUploadState::Ready { meta }, Some(sid)) => {
                                        Some(attachment_download_url(sid, meta.attachment_id, false))
                                    }
                                    _ => None,
                                }
                            })
                        } else {
                            None
                        };
                        let pct = item.progress_percent();
                        let state_class = match &item.state {
                            AttachmentUploadState::Uploading { .. } => "attachment is-uploading",
                            AttachmentUploadState::Failed { .. } => "attachment is-failed",
                            AttachmentUploadState::Ready { .. } => "attachment is-ready",
                            AttachmentUploadState::Queued => "attachment is-queued",
                        };
                        let retry_client = client.clone();
                        let retry_handles = handles.clone();
                        let remove_client = client.clone();
                        let remove_handles = handles.clone();
                        let preview_item = item.clone();
                        let preview_handles = handles.clone();
                        rsx! {
                            div { class: "{state_class}", key: "{item_id}",
                                button {
                                    r#type: "button",
                                    class: if thumb_url.is_some() { "image-preview" } else { "file-preview" },
                                    aria_label: "Preview {item.name}",
                                    onclick: move |_| {
                                        preview_text.set(None);
                                        let target_id = preview_item.id;
                                        let item_media = MediaKind::from_attachment_kind(preview_item.kind);
                                        let maybe_blob = if is_text_previewable(&preview_item, item_media) {
                                            preview_handles.blob(target_id)
                                        } else {
                                            None
                                        };
                                        preview.set(Some(preview_item.clone()));
                                        if let Some(blob) = maybe_blob {
                                            spawn(async move {
                                                let text = read_blob_text_preview(&blob).await;
                                                if preview().as_ref().is_some_and(|cur| cur.id == target_id) {
                                                    preview_text.set(text);
                                                }
                                            });
                                        }
                                    },
                                    if let Some(url) = &thumb_url {
                                        img { src: "{url}", alt: "{item.name}" }
                                    } else {
                                        span { class: "media-kind-badge", "{media.label()}" }
                                    }
                                    span { class: "attachment-meta",
                                        span { class: "attachment-name", title: "{item.name}", "{item.name}" }
                                        span { class: "attachment-size", "{format_bytes(item.byte_size)}" }
                                    }
                                }
                                if let AttachmentUploadState::Uploading { sent, total, .. } = &item.state {
                                    div { class: "attachment-progress", role: "progressbar", aria_valuenow: "{pct}", aria_valuemin: "0", aria_valuemax: "100",
                                        div { class: "attachment-progress-fill", style: "width: {pct}%;" }
                                    }
                                    span { class: "attachment-progress-text", "{format_bytes(*sent)} / {format_bytes(*total)}" }
                                }
                                if let AttachmentUploadState::Failed { message } = &item.state {
                                    span { class: "attachment-error", title: "{message}", "{message}" }
                                    button {
                                        r#type: "button",
                                        class: "attachment-retry-btn",
                                        onclick: move |_| retry_attachment(item_id, &retry_client, session, items, &retry_handles),
                                        "Retry"
                                    }
                                }
                                button {
                                    r#type: "button",
                                    class: "attachment-remove-btn",
                                    aria_label: "Remove {item.name}",
                                    onclick: move |_| remove_attachment(item_id, &remove_client, session, items, &remove_handles),
                                    "Remove"
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Some(item) = preview() {
            {
                let media = MediaKind::from_attachment_kind(item.kind);
                let img_url = if media.is_image_like() {
                    handles.object_url(item.id).or_else(|| {
                        match (&item.state, session) {
                            (AttachmentUploadState::Ready { meta }, Some(sid)) => {
                                Some(attachment_download_url(sid, meta.attachment_id, false))
                            }
                            _ => None,
                        }
                    })
                } else {
                    None
                };
                rsx! {
                    div {
                        class: "media-lightbox",
                        role: "dialog",
                        aria_modal: "true",
                        aria_label: "Attachment preview: {item.name}",
                        onkeydown: move |evt| {
                            if evt.key() == Key::Escape {
                                preview.set(None);
                                preview_text.set(None);
                            }
                        },
                        div { class: "media-lightbox-bar",
                            strong { "{item.name}" }
                            div { class: "media-lightbox-actions",
                                span { class: "media-meta", "{item.mime} · {format_bytes(item.byte_size)}" }
                                button {
                                    r#type: "button",
                                    aria_label: "Close preview",
                                    autofocus: true,
                                    onclick: move |_| {
                                        preview.set(None);
                                        preview_text.set(None);
                                    },
                                    "Close"
                                }
                            }
                        }
                        div { class: "media-lightbox-body",
                            if let Some(url) = img_url {
                                img { class: "media-lightbox-img fit", src: "{url}", alt: "{item.name}" }
                            } else if let Some(text) = preview_text() {
                                pre { class: "text-file-preview", "{text}" }
                            } else {
                                div { class: "media-binary-card",
                                    div { class: "media-binary-icon", "{media.label()}" }
                                    div { class: "media-binary-meta",
                                        strong { "{item.name}" }
                                        div { class: "media-binary-details",
                                            span { "{item.mime}" }
                                            span { "{format_bytes(item.byte_size)}" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
