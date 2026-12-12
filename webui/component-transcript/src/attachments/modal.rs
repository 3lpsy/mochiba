//! Lightbox modal for inspecting PDF, Markdown, HTML, JSON, CSV, code, and binary attachments.

use dioxus::prelude::*;
use gatehouse_webui_api::attachment_download_url;
use gatehouse_wire::{MessageAttachment, SessionId};
use mochiba_webui_component_media::{
    BinaryFileCard, CsvViewer, HtmlViewer, JsonViewer, MediaKind, PdfViewer, format_bytes,
    language_for_filename,
};
use mochiba_webui_component_ui::{CodeView, Markdown};

const MAX_INLINE_PREVIEW_BYTES: u64 = 1024 * 1024;

#[component]
pub(super) fn AttachmentPreviewModal(
    session: SessionId,
    attachment: MessageAttachment,
    onclose: EventHandler<()>,
) -> Element {
    let media = MediaKind::from_attachment_kind(attachment.kind);
    let url = attachment_download_url(session, attachment.attachment_id, false);
    let dl_url = attachment_download_url(session, attachment.attachment_id, true);
    let needs_text = !media.is_binary_stream() && attachment.byte_size <= MAX_INLINE_PREVIEW_BYTES;
    let mut is_markdown_source = use_signal(|| false);
    let fetch_url = url.clone();
    let fetched = use_resource(move || {
        let fetch_url = fetch_url.clone();
        async move {
            if !needs_text {
                return Ok(String::new());
            }
            fetch_attachment_text(&fetch_url).await
        }
    });

    rsx! {
        div {
            class: "media-lightbox",
            role: "dialog",
            aria_modal: "true",
            aria_label: "Attachment preview: {attachment.filename}",
            onkeydown: move |evt| {
                if evt.key() == Key::Escape {
                    onclose.call(());
                }
            },
            div { class: "media-lightbox-bar",
                div { class: "media-toolbar-info",
                    span { class: "media-kind-badge", "{media.label()}" }
                    strong { "{attachment.filename}" }
                    span { class: "media-meta", "{format_bytes(attachment.byte_size)}" }
                }
                div { class: "media-lightbox-actions",
                    if media == MediaKind::Markdown && needs_text {
                        div { class: "media-mode-tabs", role: "tablist", aria_label: "Markdown view",
                            button {
                                r#type: "button",
                                role: "tab",
                                aria_selected: !is_markdown_source(),
                                class: if is_markdown_source() { "" } else { "active" },
                                onclick: move |_| is_markdown_source.set(false),
                                "Rendered"
                            }
                            button {
                                r#type: "button",
                                role: "tab",
                                aria_selected: is_markdown_source(),
                                class: if is_markdown_source() { "active" } else { "" },
                                onclick: move |_| is_markdown_source.set(true),
                                "Source"
                            }
                        }
                    }
                    a { class: "button", href: "{dl_url}", download: "{attachment.filename}", "Download" }
                    button { r#type: "button", autofocus: true, onclick: move |_| onclose.call(()), "Close" }
                }
            }
            div { class: "media-lightbox-body is-document",
                if media == MediaKind::Pdf {
                    PdfViewer {
                        src: url,
                        name: attachment.filename.clone(),
                        byte_size: Some(attachment.byte_size),
                    }
                } else if !needs_text {
                    BinaryFileCard {
                        name: attachment.filename.clone(),
                        media_type: attachment.media_type.clone(),
                        byte_size: attachment.byte_size,
                        download_url: url,
                        kind: media,
                    }
                } else {
                    match fetched.read().as_ref() {
                        None => rsx! { p { class: "muted", "Loading attachment..." } },
                        Some(Err(err)) => rsx! { p { class: "error", role: "alert", "{err}" } },
                        Some(Ok(text)) => match media {
                            MediaKind::Markdown if is_markdown_source() => rsx! {
                                CodeView {
                                    text: text.clone(),
                                    language: Some("markdown".into()),
                                }
                            },
                            MediaKind::Markdown => rsx! { Markdown { text: text.clone() } },
                            MediaKind::Html => rsx! {
                                HtmlViewer {
                                    html: text.clone(),
                                    name: attachment.filename.clone(),
                                    download_url: Some(url),
                                }
                            },
                            MediaKind::Json => rsx! {
                                JsonViewer { text: text.clone(), name: attachment.filename.clone() }
                            },
                            MediaKind::Csv => rsx! {
                                CsvViewer { text: text.clone(), name: attachment.filename.clone() }
                            },
                            _ => rsx! {
                                CodeView {
                                    text: text.clone(),
                                    language: language_for_filename(&attachment.filename).map(str::to_owned),
                                }
                            },
                        },
                    }
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn fetch_attachment_text(url: &str) -> Result<String, String> {
    let response = gloo_net::http::Request::get(url)
        .credentials(web_sys::RequestCredentials::Include)
        .send()
        .await
        .map_err(|_| "Could not load attachment content.".to_owned())?;
    if !response.ok() {
        return Err(format!(
            "Could not load attachment (HTTP {}).",
            response.status()
        ));
    }
    response
        .text()
        .await
        .map_err(|_| "Attachment is not valid UTF-8 text.".to_owned())
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::unused_async)]
async fn fetch_attachment_text(_url: &str) -> Result<String, String> {
    Err("Preview requires a browser.".to_owned())
}
